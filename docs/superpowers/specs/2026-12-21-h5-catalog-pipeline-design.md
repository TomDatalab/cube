# Catálogo dos h5 pela plataforma, conferido com a camada curated — design

Caminho escolhido pelo usuário em 2026-12-21: "sim, comece pelo catálogo dos h5" (caminho A; B e C ficam para depois).
Conexão e leitor: "as duas coisas, conector existente e leitor como está".

## Intenção

A camada `curated` do storage `bossa` (container `curated`) foi gerada por scripts Python avulsos
(`curated/_pipeline/pipeline.tgz`: `process.py`, `converters.py`). O objetivo é provar que os
componentes da nossa plataforma (conexão, Data Pipelines, SofiaDB, modelo Cube e dashboards)
chegam ao mesmo resultado. Esta primeira fase cobre os arquivos `.h5` originais: o maior volume
(101.833 arquivos, 34,5 TB, 9 datasets), lidos só pelo cabeçalho.

O resultado tem duas partes:
1. o catálogo dos h5 gerado pela plataforma, como cubo, com dashboards separados por tipo de instalação;
2. a conferência campo a campo com `curated/metadata/*.parquet`, com cada divergência explicada.

## Metas
- Conexão do bossa.buronius.com com o storage `bossa`, pelo conector Azure Storage que já existe, só leitura.
- Um pipeline, montado só com componentes da plataforma (pela tela ou pela API, nunca código avulso),
  que lê o cabeçalho de cada `.h5` do container `data` e grava uma linha por arquivo no SofiaDB do bossa.
- As regras de extração (início, fim, taxa, canais, layout etc.) ficam visíveis no pipeline,
  em componentes SQL/Derived, não escondidas no código Rust.
- Um segundo passo do pipeline compara com o `curated/metadata` e grava as divergências.
- Modelo Cube e dashboards na organização `bossa`, com filtros por tipo (poço = `borehole`, `telecom`,
  `subsea`, `buried`), sensor, local, campanha, interrogador, poço/fibra, nível e período.

## Fora do escopo (fases seguintes)
- SEG-Y, TDMS, DAT, XML e documentos (fase B), e a conversão para h5 (fase C).
- Corrigir ou regravar a camada `curated`. Ela é a referência e só é lida.
- Comparar a coluna `extra` (JSON livre do script) campo a campo; ela é guardada, não conferida.
- Processar o sinal (RMS, cascata). Os dashboards desta fase são de inventário.

## Anti-metas (falharia mesmo "funcionando")
- Reproduzir as regras do script em Rust específico para este caso: a prova seria do código, não dos componentes.
- Escrever qualquer coisa no container `curated` ou `data`.
- Mostrar a credencial da conexão em tela, log, commit ou memória.
- Baixar os arquivos inteiros: 34,5 TB. Só faixas do cabeçalho são lidas.

## Fatos levantados
- O nome da pasta traz o tipo (convenção `NAMING.md` do repo bossa-app, 9 campos separados por `_`):
  `sensor_deployment_source_site_YYYY-MM_campaign_interrogator_fiber_level`.
- O `curated/metadata` tem 25 colunas por arquivo (folder, source_path, h5_status, instrument,
  start_time, end_time, duration_s, sampling_rate_hz, n_samples, n_channels, spatial_sampling_m,
  gauge_length_m, data_units, data_layout, data_dtype, data_shape, extra, error, …).
  Para h5: 101.831 linhas `original_h5` e 2 `error`.
- As regras do script para h5 estão em `converters.py` (`h5_metadata`, `_find`, `_TIME_KEYS`,
  `_END_KEYS`, `_FS_KEYS`, `_DX_KEYS`, `_GL_KEYS`, `_UNIT_KEYS`, `_to_iso_any`, `_instrument_from_path`).
  O script lê atributos até profundidade 3, ignora `DIMENSION_LIST`/`REFERENCE_LIST`, escolhe como
  dataset principal o de mais elementos, infere o layout (time,channel ou channel,time) e calcula
  `end_time` = início + (n_samples − 1) / taxa quando falta.
- O driver já tem um leitor de cabeçalho HDF5 por faixas (`cubedriver/src/minio/catalog/hdf5.rs`,
  `read_header(Arc<dyn Ranged>)`), que devolve os atributos por caminho e os datasets com shape e
  dtype em JSON. Falta uma implementação de `Ranged` sobre o Azure (o `download_to` por faixas já existe).
- A VM `vm-siad-dev` fica em `northcentralus`, mesma região do storage `bossa` (rg `rg-petrobras`):
  leitura sem custo de saída entre regiões.
- O conector Azure aceita hoje `CUBEJS_DB_AZURE_AUTH` = `key`, `sas` ou `cli`. `cli` usa o `az login`
  da máquina; na VM não há login, por isso a conexão do bossa usa SAS.

## Decisões
1. **Conector existente** (decisão do usuário: "conector existente"). A conexão `bossa_storage` na
   organização `bossa` usa o conector Azure Storage como ele é hoje, com `CUBEJS_DB_AZURE_AUTH=sas`:
   - *decisão de quem constrói:* um SAS de conta só de leitura (serviço blob, permissões `r` e `l`,
     tipos `sco`, só HTTPS), válido até 2027-12-31, gerado com o login do Azure desta sessão. Só
     leitura, sem a chave da conta, e revogável girando a chave que o assina;
   - o SAS vai direto do comando que o gera para a API da conexão, sem passar por tela ou arquivo;
   - container padrão `data`, consultas via `bossa_sfdb`.
   Nenhum código novo de autenticação; a VM não recebe papel no Azure.
2. **Modo "só cabeçalho" na fonte Azure.** `source.azure` ganha a opção `read: "headers"`. Lista os
   arquivos pelo glob (ex.: `*/**/*.h5`) e devolve uma linha por arquivo, sem baixá-lo:
   `folder, source_path, source_size_bytes, source_last_modified, header (JSON: attributes e datasets),
   header_error`. Um arquivo que falha vira linha com `header_error`, não derruba a execução.
   Funciona com o particionamento por arquivos da Fase 1 (`settings.partition`).
3. **Regras no pipeline.** Um componente SQL (DuckDB) aplica as regras do script sobre o JSON:
   mesmas listas de chaves e mesma ordem de prioridade, mesma conversão de tempo, mesma inferência de
   layout. Os campos do nome da pasta viram colunas (sensor, deployment, source, site, campaign_month,
   campaign, interrogator, fiber, level).
4. **Destinos no SofiaDB do bossa** (`sink.connection` → `bossa_sfdb`), banco `das_catalog`:
   - `h5_files`: uma linha por arquivo com as colunas do curated + as da pasta; `PARTITION BY
     (deployment, toYYYYMM(start_time))`, `ORDER BY (folder, start_time, source_path)`.
   - `h5_compare`: uma linha por arquivo e campo: `source_path, folder, deployment, field,
     curated_value, platform_value, match`. Também os arquivos que só existem de um lado.
5. **Regra de igualdade.** Números: iguais com tolerância relativa 1e-9. Datas: iguais ao microssegundo,
   em UTC. Textos: iguais exatamente. Nulo = nulo conta como igual. Campos conferidos: instrument,
   start_time, end_time, duration_s, sampling_rate_hz, n_samples, n_channels, spatial_sampling_m,
   gauge_length_m, data_units, data_layout, data_dtype, data_shape, h5_status.
6. **Referência lida pela própria plataforma**: `source.azure` no container `curated`,
   `metadata/*.parquet` (~50 MB), filtrado em `source_format = 'h5'`.
7. **Cubo e dashboards** (organização `bossa`, workspace dela):
   - "Catálogo h5": arquivos, TB, horas de aquisição, canais; por tipo, local, campanha, poço/fibra,
     instrumento e mês; tabela de arquivos com o caminho.
   - "Conferência com curated": % de concordância por campo e por dataset, e a lista de divergências.
   - Filtros de topo, nesta ordem: tipo → local → poço/fibra → período. Os rótulos em português
     (poço, telecom, submarino, enterrado) vêm do modelo; os valores gravados seguem o NAMING.md.
8. **Onde roda**: no cube-server do bossa.buronius.com, que roda direto na VM `vm-siad-dev`
   (binário `bin/cube-server`, fora de contêiner; só o Postgres usa Docker).
   É publicado pelo pipeline do Azure DevOps (com o passo obrigatório de marca bossa).
9. **Uma publicação para todo o Rust** *(decisão de quem constrói)*: o modo `headers` e as chaves
   do sink vão juntos em um deploy, antes da primeira execução. O ciclo encontrar → corrigir → rodar
   de novo das divergências mexe só no SQL do pipeline, sem novo deploy.
10. **Chaves da tabela pelo próprio sink** *(decisão de quem constrói)*: hoje o `sink.connection` cria
    `MergeTree ORDER BY tuple()` com todas as colunas `Nullable`. Ele ganha, de forma genérica, as
    opções `orderBy` e `partitionBy`; as colunas usadas nelas são criadas não nulas, e o SQL do
    pipeline garante isso (`coalesce(start_time, toDateTime64(0, 6))`, `deployment` sempre preenchido
    pelo nome da pasta). Nada de DDL à mão.
11. **Fidelidade ao script** *(decisão de quem constrói, pela intenção "chegar ao mesmo resultado")*:
    o SQL reproduz o comportamento do script, inclusive as peculiaridades (texto cru quando a data não
    é reconhecida, `_find` pela folha e depois pelo caminho sem caixa, o filtro de unidades, `_num`
    cortando no primeiro espaço). Cada peculiaridade é listada no relatório como observação, para uma
    decisão futura, mas não conta como divergência.
12. **Leitor HDF5 como está** (decisão do usuário: "leitor como está"). O `hdf5.rs` não muda: segue
    parando em 3 níveis de grupos e 200 objetos, descartando atributos grandes e percorrendo os grupos
    em largura. As divergências que isso causa contra o `h5py` entram no relatório como "diferença do
    leitor", com a contagem por causa, para decidir depois se vale ajustar o leitor.

## Critério de sucesso
- 101.833 arquivos h5 do curated presentes no `h5_files` (os 2 com erro também, com o erro).
- Cada campo conferido com concordância medida. Toda divergência tem causa escrita em uma de três
  classes: regra do pipeline errada (corrigir no pipeline e rodar de novo), diferença do leitor HDF5
  (Rust × h5py: registrar e decidir), ou erro do script (registrar; o curated não é alterado).
- A meta é 100% nos campos numéricos e de tempo, descontadas as diferenças do leitor; o relatório
  final diz quanto foi alcançado e quanto cada classe explica.

## Restrições
- Nenhuma senha ou token aparece em log, tela, commit ou memória.
- Deploy no bossa só pelo pipeline do Azure DevOps, com backup e com a troca do logo.
- Operações em dados vivos: só leitura no storage; no SofiaDB, apenas o banco novo `das_catalog`.

## Abordagens consideradas
- **A — catálogo dos h5 primeiro (escolhida).** Maior volume, só cabeçalho, testa a plataforma ponta a ponta.
- B — também ler cabeçalhos de SEG-Y, TDMS e DAT, para o catálogo inteiro (1,45 milhão de linhas). Próxima fase.
- C — repetir a conversão para h5 e comparar os arquivos gerados (~16 TB lidos). Fase final, na VM.

## Deixado para quem constrói
- Nomes internos, a forma exata do JSON do cabeçalho e como o SQL percorre os atributos.
- Paralelismo da leitura de cabeçalhos e o número de arquivos por partição.
- Layout visual dos dashboards, desde que os filtros e medidas acima existam.
