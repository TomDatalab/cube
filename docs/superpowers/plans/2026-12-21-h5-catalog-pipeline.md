# Catálogo dos h5 pela plataforma — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Gerar no bossa.buronius.com, só com componentes da plataforma, o catálogo dos 101.833 `.h5` do storage `bossa` e conferi-lo campo a campo com `curated/metadata`, com cubo e dashboards por tipo de instalação.

**Architecture:** A fonte `source.azure` ganha o modo `read: "headers"`, que usa o leitor HDF5 por faixas que o driver já tem (`AzureStorageDriver::h5_header`) e devolve uma linha por arquivo com o cabeçalho em JSON. Um componente SQL (DuckDB) aplica as regras de `converters.py`, e o `sink.connection` grava no SofiaDB do bossa com partição e ordenação. Um segundo pipeline compara com o parquet do curated. Modelo Cube e dashboards são criados pela API.

**Tech Stack:** Rust (cubedriver, cubeserver/pipelines, DuckDB), React/TS (playground), SofiaDB (dialeto ClickHouse), Azure Blob (SAS), Azure DevOps (deploy).

**Spec:** `docs/superpowers/specs/2026-12-21-h5-catalog-pipeline-design.md`

## Global Constraints

- O leitor `cubedriver/src/minio/catalog/hdf5.rs` não muda ("leitor como está").
- Nenhum código novo de autenticação; conexão `bossa_storage` com `CUBEJS_DB_AZURE_AUTH=sas`, SAS de conta `--services b --resource-types sco --permissions rl --https-only --expiry 2027-12-31`.
- Credenciais (SAS, senhas, tokens) nunca aparecem em saída, arquivo versionado, commit ou memória: vão de comando para variável de shell para a API.
- Containers `data` e `curated`: só leitura. No SofiaDB do bossa, só o banco `das_catalog`.
- Regras do script em SQL do pipeline, reproduzindo inclusive as peculiaridades (spec, decisão 11). Nada de regra específica em Rust.
- Igualdade: números com tolerância relativa 1e-9; datas ao microssegundo em UTC; textos exatos; nulo = nulo é igual.
- Campos conferidos: instrument, start_time, end_time, duration_s, sampling_rate_hz, n_samples, n_channels, spatial_sampling_m, gauge_length_m, data_units, data_layout, data_dtype, data_shape, h5_status.
- Tabelas: `das_catalog.h5_files` com `PARTITION BY (deployment, toYYYYMM(start_key))` e `ORDER BY (folder, start_key, source_path)`, onde `start_key` = `start_time` com 1970-01-01 no lugar de nulo (chaves não podem ser nulas; `start_time` continua nulo como no curated); `das_catalog.h5_compare`.
- Deploy no bossa só pelo Azure DevOps (pipeline 4), com o passo de marca bossa e `check-live.sh` passando.
- Repo `cube`: não fazer commit sem o usuário pedir (os passos "Commit" deste plano são pontos de verificação: rodar `git diff --stat` e seguir). No repo `sofiadb`, commits locais são permitidos (são o que o deploy usa); push não.

## Review Focus

1. Um `.h5` que não é HDF5 válido, truncado ou com cabeçalho maior que o orçamento → linha com `header_error`, `h5_status = 'error'`, a execução segue (teste: Task 1, `headers_keep_failed_files_as_rows`).
2. Pasta fora do NAMING.md (arquivo na raiz, `logs/`) → `deployment = 'na'`, nunca nulo na chave de partição (teste: Task 3, fixture `logs/x.h5`).
3. Atributos com arrays, bytes, NaN ou texto onde se espera número → as regras não quebram, o campo fica nulo ou texto cru como no script (teste: Task 3, fixtures).
4. Rodar o catálogo ou a conferência de novo → tabelas recriadas, sem linhas duplicadas (teste: Task 2, `replace_creates_with_keys` + Task 6 contagem após 2ª execução).
5. Mais de 10.000 arquivos sem partição → erro claro pedindo partição (teste: Task 1, `headers_without_partition_respect_the_limit`).

---

### Task 1: Fonte Azure em modo "só cabeçalho"

**Files:**
- Modify: `rust/cube/cubedriver/src/azure_storage.rs` (tornar `h5_header` `pub`)
- Modify: `rust/cube/cubeserver/src/pipelines/engine.rs` (`SourceFile`, `Io`, `Executor::partition_files`, novo `header_source`)
- Modify: `rust/cube/cubeserver/src/pipelines/io.rs` (listagem Azure com data; `read_source_header`)
- Modify: `rust/cube/cubeserver/src/pipelines/partitioned.rs` (partições levam `SourceFile`)
- Modify: `rust/cube/cubeserver/src/pipelines/definition.rs` (validação de `read`)
- Modify: `packages/cubejs-playground/src/pages/Pipelines/catalog.ts` (campo `read`)
- Test: testes `#[cfg(test)]` de `engine.rs`, `definition.rs`, `partitioned.rs`; `packages/cubejs-playground/src/__tests__/pipelines-graph.test.ts`

**Interfaces:**
- Produces:
  - `pub struct SourceFile { pub name: String, pub size: u64, pub modified: String }` — `modified` em `YYYY-MM-DD hh:mm:ss` UTC, vazio quando desconhecido (a listagem Azure preenche com `Blob::last_modified`; Storage deixa vazio).
  - `Io::read_source_header(&self, node: &Node, name: &str) -> Result<serde_json::Value, String>` (default: `Err("<display>: no headers here")`). ServerIo, para `source.azure`: `account.h5_header(container, name)` e devolve `header.json` (`{"attributes": {...}, "datasets": {...}}`).
  - `pub const PARALLEL_HEADERS: usize = 16;`
  - `Executor::partition_files: Option<(String, Vec<SourceFile>)>`.
  - Saída do nó em modo headers, nesta ordem: `folder VARCHAR` (primeiro segmento do caminho, ou `''` na raiz), `source_path VARCHAR`, `source_size_bytes BIGINT`, `source_last_modified TIMESTAMP` (NULL se vazio), `header JSON` (NULL em erro), `header_error VARCHAR` (NULL se ok).
  - Config: `read` ∈ `["files", "headers"]`, ausente = `files`. Com `headers`, `format`/`options` são ignorados e não validados.

- [ ] **Step 1: Escrever os testes que falham** (em `engine.rs`, com a FakeIo ganhando `headers: HashMap<String, Result<Value, String>>` e um contador de `fetch_source_file`):
  - `azure_headers_give_one_row_per_file`: 2 arquivos `das_x/a.h5` (ok, `{"attributes":{"/":{"k":1}},"datasets":{}}`) e `das_x/b.h5`; colunas exatamente as seis acima; `folder == "das_x"`; `source_size_bytes` = tamanho listado.
  - `headers_keep_failed_files_as_rows`: `b.h5` com `Err("HDF5: bad superblock")` → 2 linhas; a de `b` tem `header IS NULL` e `header_error = 'HDF5: bad superblock'`; run termina `succeeded`.
  - `headers_mode_never_fetches_files`: contador de fetch == 0.
  - `headers_without_partition_respect_the_limit`: 10.001 arquivos listados → erro contendo `partition the run by file`.
  - `definition.rs`: `read_is_files_or_headers` (`read: "x"` gera problema), `headers_read_needs_no_format` (`read: "headers"`, `format: ""` sem problemas).
  - `partitioned.rs`: `partitioned_headers_run_reads_every_file_once` — 5 arquivos, `filesPerPartition: 2`, `parallel: 2` → 3 partições, 5 linhas no sink, cada nome lido uma vez.
- [ ] **Step 2: Rodar e ver falhar.** Run: `cd rust/cube && cargo test -p cubeserver --lib pipelines:: -j 4 2>&1 | tail -20`. Expected: erros de compilação/FAIL nos testes novos.
- [ ] **Step 3: Implementar.** `file_source` desvia para `header_source(node)` quando `read == "headers"`. Leitura com `futures::stream::iter(..).buffer_unordered(PARALLEL_HEADERS)`, resultado ordenado por `source_path`; carga no DuckDB por um NDJSON local lido com `read_json(path, columns={...})` com os tipos acima (o arquivo some com o guard `Copies`). Prévia lê `PREVIEW_FILES`. `partitioned.rs` passa os `SourceFile` inteiros.
- [ ] **Step 4: Campo no editor.** Em `catalog.ts`, `source.azure` ganha `{ key: 'read', label: 'Read', kind: 'select', options: labelled([['files','Whole files'],['headers','HDF5 headers only']]) }` (default `files`); os campos de `FILE_READ_FIELDS` ganham `show: (c) => c.read !== 'headers'`. Teste vitest `azure source offers a headers-only read` (campo existe; `format` escondido com `read: 'headers'`).
- [ ] **Step 5: Rodar e ver passar.** Run: `cargo test -p cubeserver --lib pipelines:: -j 4` e `cd packages/cubejs-playground && npx vitest run src/__tests__/pipelines-graph.test.ts && npx tsc --noEmit -p .`. Expected: tudo passa.
- [ ] **Step 6: Checkpoint** (`git diff --stat`; sem commit no `cube`).

### Task 2: Partição e ordenação no `sink.connection`

**Files:**
- Modify: `rust/cube/cubeserver/src/pipelines/sql_out.rs` (`create_table`)
- Modify: `rust/cube/cubeserver/src/pipelines/engine.rs` (`sink_connection` passa as chaves)
- Modify: `rust/cube/cubeserver/src/pipelines/definition.rs` (validação)
- Modify: `packages/cubejs-playground/src/pages/Pipelines/catalog.ts` (campos)

**Interfaces:**
- Produces:
  - `pub struct TableKeys { pub order_by: Vec<String>, pub partition_by: Option<String> }` (`Default` = sem chaves, comportamento atual).
  - `pub fn create_table(dialect: Dialect, table: &str, columns: &[(String, Class, String)], keys: &TableKeys) -> Result<String, String>`.
  - Config do sink: `orderBy: [colunas]`, `partitionBy: "expressão"`. Só para dialeto ClickHouse: em outro dialeto, com chaves → `Err("Order and partition keys apply to SofiaDB/ClickHouse tables only")`. Colunas em `orderBy` e colunas cujo nome aparece como identificador em `partitionBy` são criadas sem `Nullable`. Uma coluna de `orderBy` que não existe na entrada → erro com o nome dela.

- [ ] **Step 1: Testes que falham** (em `sql_out.rs` e `engine.rs`):
  - `clickhouse_table_with_keys`: colunas `deployment Text, start_time Timestamp, folder Text, n Int`, keys `order_by ["folder","start_time"]`, `partition_by "deployment, toYYYYMM(start_time)"` → exatamente `CREATE TABLE "t" ("deployment" String, "start_time" DateTime64(6), "folder" String, "n" Nullable(Int64)) ENGINE = MergeTree PARTITION BY (deployment, toYYYYMM(start_time)) ORDER BY ("folder", "start_time")`.
  - `keys_rejected_outside_clickhouse`: Postgres + keys → `Err` com a frase acima; sem keys → igual a hoje.
  - `unknown_order_column_is_an_error`.
  - `definition.rs`: `partition_by_is_one_expression` — `partitionBy` com `;` gera problema.
  - `engine.rs`: `replace_creates_with_keys` — FakeConn ClickHouse registra o DDL; rodar duas vezes em `replace` → dois `DROP` + dois `CREATE` com `PARTITION BY`, contagem final = linhas de uma execução.
- [ ] **Step 2: Rodar e ver falhar.** Run: `cargo test -p cubeserver --lib pipelines:: -j 4`. Expected: FAIL nos novos.
- [ ] **Step 3: Implementar** e atualizar os 3 chamadores de `create_table` em `engine.rs`.
- [ ] **Step 4: Campos no editor** (`sink.connection`): `orderBy` (`kind: 'columns'`) e `partitionBy` (`kind: 'text'`, placeholder `deployment, toYYYYMM(start_time)`), visíveis quando `mode` é `create`/`replace` ou `createIfMissing`. Teste vitest `table sink offers order and partition keys`.
- [ ] **Step 5: Rodar e ver passar** (mesmos comandos da Task 1, Step 5) e a suíte inteira: `npx vitest run` → todos passam.
- [ ] **Step 6: Checkpoint.**

### Task 3: Regras do script em SQL e o pipeline "Catálogo h5"

**Files (repo sofiadb):**
- Create: `cube-rust/deploy/h5-catalog/rules.sql` — o SELECT do componente `transform.sql` (entrada `input`).
- Create: `cube-rust/deploy/h5-catalog/catalog.pipeline.json` — definição: `source.azure` (`connection` = `${CONNECTION}`, `container: "data"`, `pattern: "*.h5"`, `read: "headers"`) → `transform.sql` (rules.sql) → `sink.connection` (`${SOFIADB}`, `das_catalog.h5_files`, `mode: "replace"`, `orderBy: ["folder","start_key","source_path"]`, `partitionBy: "deployment, toYYYYMM(start_key)"`); `settings.partition = { source: <id da fonte>, filesPerPartition: 500, parallel: 8 }`.
- Create: `cube-rust/deploy/h5-catalog/apply.py` — cria ou atualiza (pelo nome) os pipelines desta pasta na organização via API; lê `CUBE_URL`, `CUBE_USER`, `CUBE_PASSWORD`, `CUBE_ORG`, `CONNECTION`, `SOFIADB`; nunca imprime credencial.
- Create: `cube-rust/deploy/h5-catalog/fixtures/` — cabeçalhos JSON de amostra para testar as regras.
- Create: `cube-rust/deploy/h5-catalog/test_rules.py` — testa `rules.sql` pelo próprio servidor: monta uma definição `source.inline` (linhas das fixtures, nas seis colunas da Task 1) → `transform.sql` (rules.sql) e chama `POST /cube/v1/pipelines/preview` `{definition, node, limit}` no servidor local; compara a saída com a linha esperada. (O Python local não tem DuckDB e não se baixa nada: o DuckDB que vale é o do servidor.)

**Interfaces:**
- Consumes: as seis colunas da Task 1.
- Produces: colunas de `h5_files` = as 25 do curated (`folder … processed_at`, com `extra` = o `header` cru) + `sensor, deployment, source, site, campaign_month, campaign, interrogator, fiber, level` (do nome da pasta, `'na'` quando a pasta tem menos de 9 campos). `deployment` e `folder` nunca nulos; `start_time` = `coalesce(start_time, TIMESTAMP '1970-01-01')` só na coluna de chave `start_key`, mantendo `start_time` nulo como no curated. (A partição usa `toYYYYMM(start_key)`; `ORDER BY (folder, start_key, source_path)`.)

As regras são as de `converters.py`, lidas do código e não reescritas aqui: `h5_metadata` (linhas 443-503), `_find` (431-441), listas de chaves (423-428), `_num`/`_int`/`_str`/`_to_iso_any`/`_instrument_from_path` (504-563), `_meta` (108-122). Pontos que o SQL precisa reproduzir:
1. Achatar os atributos como o script: chave da raiz = nome; de grupo/dataset = `caminho_sem_barra_inicial/nome`; só profundidade de caminho ≤ 3 (`name.count("/")`); ignorar `DIMENSION_LIST`/`REFERENCE_LIST`. Ordem: raiz primeiro, depois caminhos em ordem lexicográfica (aproxima o `visititems` do h5py; o que diferir é "diferença do leitor").
2. `_find`: para cada chave da lista, na ordem: primeiro atributo cuja folha é igual à chave; senão, chave inteira igual sem caixa.
3. Dataset principal = o de maior produto do shape (empate: o primeiro na ordem acima); layout pelas três regras de `h5_metadata`.
4. `end_time` calculado quando falta; `instrument` pelo caminho antes dos atributos; `data_units` pelo subconjunto de atributos do script; `duration_s` sempre nulo; `h5_status = 'original_h5'` (ou `'error'` com `error = header_error`); `h5_container = 'data'`, `h5_path = source_path`, `h5_size_bytes = source_size_bytes`.
5. Tempos formatados como o script (`_iso`: UTC com `Z`), e texto cru quando não reconhecido; o cast para TIMESTAMP é feito com `try_cast`, então texto cru vira nulo na coluna de tempo e fica em `start_time_raw`.

- [ ] **Step 0: Deploy local** do servidor com as Tasks 1–2 (backup `bin/cube-server` e `playground` para `*.bak-<stamp>`, copiar, reiniciar; `/readyz` 200).
- [ ] **Step 1: Fixtures que falham.** Baixar (com o login local, só leitura) 1 arquivo de cada um dos 9 datasets h5 e gerar o cabeçalho com o servidor local (prévia do pipeline com `read: "headers"`); salvar os JSON em `fixtures/` com a linha esperada tirada de `curated/metadata` (mesmo `source_path`). Somar 3 fixtures artificiais: `logs/x.h5` (pasta fora do padrão), atributo de tempo com texto não reconhecido, atributo numérico com NaN/array. `test_rules.py` compara campo a campo com a regra de igualdade. Run: `CUBE_URL=http://127.0.0.1:4000 python3 -I cube-rust/deploy/h5-catalog/test_rules.py` (servidor local já com a Task 1, ver Step 4 para o deploy local; credenciais do admin local lidas do `.env` para variável). Expected: FAIL (rules.sql não existe).
- [ ] **Step 2: Escrever `rules.sql`** até todas as fixtures reais baterem; as artificiais conferem o comportamento do script (texto cru, nulo, `'na'`).
- [ ] **Step 3: Rodar e ver passar.** Expected: `9 + 3 fixtures: all fields match`.
- [ ] **Step 4: Ensaio local.** `apply.py` contra `http://127.0.0.1:4000`, org `bossa`, `CONNECTION=bossa_azure`, `SOFIADB=bossa_sfdb`, mas com `prefix` de um dataset pequeno (`das_borehole_oedi_brady-nv_2016-03_porotomo_silixa_vertical_raw/`). Rodar. Expected: run `succeeded`, linhas = arquivos h5 do dataset no curated, tabela com `PARTITION BY` (`SHOW CREATE TABLE das_catalog.h5_files`).
- [ ] **Step 5: Commit no sofiadb**, com a linha Co-Authored-By.

### Task 4: Pipeline "Conferência com curated"

**Files (repo sofiadb):**
- Create: `cube-rust/deploy/h5-catalog/compare.sql`
- Create: `cube-rust/deploy/h5-catalog/compare.pipeline.json` — `source.connection` (`das_catalog.h5_files`) + `source.azure` (`container: "curated"`, `prefix: "metadata/"`, `pattern: "*.parquet"`, `format: "parquet"`) → `transform.sql` (compare.sql, filtra `source_format = 'h5'` no curated) → `sink.connection` `das_catalog.h5_compare`, `mode: "replace"`, `orderBy: ["deployment","folder","field","source_path"]`, `partitionBy: "deployment"`.

**Interfaces:**
- Produces: `h5_compare(source_path, folder, deployment, field, curated_value, platform_value, match Bool, side)` — `side` ∈ `both`, `curated_only`, `platform_only`; uma linha por arquivo × campo para `both`; uma linha por arquivo (field `'*'`) para os outros dois. Valores como texto canônico (números com `%.17g`, tempos ISO UTC com microssegundos).

- [ ] **Step 1: Teste que falha.** Em `test_rules.py` (mesmo caminho pelo preview do servidor, duas `source.inline`), `compare_marks_tolerance_and_sides`: curated `sampling_rate_hz = 1000.0` × plataforma `1000.0000000001` → `match = true`; `n_channels 100` × `101` → `false`; nulo × nulo → `true`; um arquivo só no curated → `curated_only`. Expected: FAIL.
- [ ] **Step 2: Escrever `compare.sql`.** Step 3: ver passar.
- [ ] **Step 4: Ensaio local** no mesmo dataset da Task 3. Expected: `side='both'` para todos os arquivos; relatório `SELECT field, avg(match) … GROUP BY field` impresso. Divergências viram ajustes em `rules.sql` (voltar à Task 3, Step 2) ou são classificadas.
- [ ] **Step 5: Commit no sofiadb.**

### Task 5: Modelo Cube e dashboards

**Files (repo sofiadb):**
- Create: `cube-rust/deploy/h5-catalog/dashboards.py` — no padrão de `fiber-dashboards.py`: cria ou atualiza o modelo "Catálogo h5" (cubos `h5_files` e `h5_compare` sobre `${SOFIADB}`) e os dashboards "Catálogo h5" e "Conferência com curated" na organização.

**Interfaces:**
- Cubo `h5_files`: dimensões `deployment` (rótulos: borehole → Poço, telecom → Telecom, subsea → Submarino, buried → Enterrado, outros como vêm), `sensor`, `site`, `campaign`, `interrogator`, `fiber` ("Poço/fibra"), `level`, `instrument`, `folder`, `source_path`, `start_time` (time); medidas `files` (count), `tb` (sum `source_size_bytes`/1e12), `hours` (sum de `(end_time − start_time)` em horas), `channels_max`.
- Cubo `h5_compare`: dimensões `field`, `folder`, `deployment`, `side`, `match`; medidas `rows`, `match_rate` (avg match).
- Dashboard "Catálogo h5": filtros no topo nesta ordem: Tipo → Local → Poço/fibra → Período; cartões (arquivos, TB, horas); barras por tipo e por dataset; linha por mês; tabela de arquivos.
- Dashboard "Conferência com curated": concordância por campo (barras), por dataset (tabela), lista de divergências (`match = false`).

- [ ] **Step 1: Rodar contra o servidor local** (org `bossa`) depois do ensaio da Task 4. Expected: o script termina sem erro; ao rodar de novo, informa "kept" e não duplica.
- [ ] **Step 2: Conferir na tela** (playwright, sem snapshot da tela de login): o filtro Tipo = Poço muda os números; a consulta gerada tem `WHERE deployment = 'borehole'` (log do SofiaDB ou SQL do Explorer).
- [ ] **Step 3: Commit no sofiadb.**

### Task 6: Publicar e rodar no bossa

- [ ] **Step 1: Sincronizar** `rust/cube` e `packages/cubejs-playground` do cube para `sofiadb/cube-rust` (mesmo rsync do commit `4b8271a0a7`, usando `/data/home/...`) e commit local no sofiadb.
- [ ] **Step 2: Rodar o pipeline 4 do Azure DevOps.** Run: `az pipelines run --id 4 --org https://dev.azure.com/BLKML --project SIAD`; acompanhar com `adowatch.sh`. Expected: `succeeded`, incluindo "bossa brand on the live site".
- [ ] **Step 3: Conexão `bossa_storage`.** Gerar o SAS (`az storage account keys list` → `az storage account generate-sas` com os parâmetros das Global Constraints, tudo em variáveis de shell) e criar a conexão pela API do bossa com o usuário `bossa-owner` (senha lida de `setup-credentials.json` para variável). Se o papel dele não permitir, parar e pedir ao usuário. Expected: a conexão lista o container `data` (prévia de `source.azure` com `read: headers` em 5 arquivos).
- [ ] **Step 4: `apply.py` e `dashboards.py`** contra `https://bossa.buronius.com`, `CONNECTION=bossa_storage`, `SOFIADB=bossa_sfdb`, sem o `prefix` do ensaio.
- [ ] **Step 5: Rodar o catálogo inteiro.** Expected: `succeeded`; `SELECT count() FROM das_catalog.h5_files` = 101.833 (ou a diferença explicada por arquivos fora do curated); painel "Where the time went" registrado no relatório.
- [ ] **Step 6: Rodar a conferência; corrigir regras** em `rules.sql` e rodar de novo até restarem só divergências classificadas como "diferença do leitor" ou "erro do script".
- [ ] **Step 7: Relatório.** Create `cube-rust/deploy/h5-catalog/REPORT.md`: totais, concordância por campo, divergências por classe com contagem e exemplos, peculiaridades do script, tempos da execução. Commit no sofiadb.
