# Model com várias conexões (federação com DataFusion)

## Intenção

Hoje um model usa **uma** conexão (`Definition.data_source`): as tabelas do
canvas, a checagem de colunas, Criar no banco e o Build usam essa conexão, e
cada cube gerado escreve um único `data_source` no YAML. O planner gera um SQL
e o manda para um banco só.

O usuário quer **gerar um cube com múltiplos data sources**: no mesmo model,
usar tabelas de **todas as conexões da organização** (por exemplo
`dfos.fibercable` no ClickHouse `bossa_sfdb` e `fiberconnection` no SQLite
`bossa`) e **ligar essas tabelas por joins**, como já se faz dentro de um banco.

Como nenhum banco enxerga o outro, o join entre conexões roda num motor de
federação dentro do `cube-server`: **Apache DataFusion** (escolha do usuário,
que recusou o DuckDB para isso). Cada tabela de outra conexão é lida pelo
**driver que já existe** para ela (`cubedriver`, 30 conectores), recebendo só
as colunas e os filtros necessários, no dialeto daquele banco; o DataFusion faz
o join e as agregações.

## Metas

1. **Tabela com conexão própria no canvas.** Cada tabela do model pode vir de
   qualquer conexão da organização dona do model. A conexão do model continua
   sendo a padrão (tabelas sem conexão própria usam a do model).
2. **Joins entre conexões.** Ligações entre tabelas de conexões diferentes são
   permitidas e geram, no Build, um cube que consulta as duas.
3. **Cubes de uma conexão não mudam.** Um cube cujas tabelas estão todas numa
   conexão continua sendo gerado e consultado exatamente como hoje (SQL direto
   no banco, com o dialeto do banco). A federação só entra quando precisa.
4. **Federação genérica.** Funciona para qualquer conector implementado, porque
   lê pelo `Driver` do `cubedriver`, não por conectores próprios do DataFusion.
5. **Pushdown.** Para cada tabela de origem, o banco recebe só as colunas
   usadas, os filtros traduzíveis para o dialeto dele e o `LIMIT` quando não há
   join nem agregação acima.
6. **Erros claros.** Uma conexão fora do ar, sem permissão ou lenta gera um
   erro que nomeia a conexão e a tabela (em português, como os demais erros do
   model).

## Não-metas (agora)

- Cache/cópia materializada de tabelas (opção "federação com cache") — pode vir
  depois, sobre esta base.
- Empurrar agregações (`GROUP BY`) ou joins inteiros para o banco de origem
  quando as duas tabelas do join estão na mesma conexão dentro de um cube
  federado. Na v1 cada tabela é lida separadamente.
- Pre-aggregations / Cube Store em cubes federados.
- Escrever em conexões pela federação (é só leitura).
- Joins entre organizações: só conexões da organização dona do model.

## Anti-metas (seria fracasso mesmo funcionando)

- Um cube de uma conexão só ficar mais lento ou mudar de SQL.
- A federação ler a tabela inteira de um banco grande quando a consulta tem um
  filtro que o banco poderia aplicar.
- O servidor cair ou travar outras consultas por falta de memória num join
  grande: deve falhar com erro claro.
- Um usuário consultar, pelo cube federado, uma conexão a que a organização
  não tem acesso.

## Restrições

- Rust, no workspace `rust/cube`. O workspace já usa `arrow` 58: a versão do
  `datafusion` deve usar o mesmo `arrow` (uma só cópia do arrow no binário).
  O `datafusion` 7.0.0 que já aparece no `Cargo.lock` é de outra dependência e
  não deve ser usado.
- Nova feature Cargo `federation` no `cubedriver`, ligada por padrão, como as
  dos conectores.
- Sem serviço novo: tudo dentro do `cube-server`.
- O deploy segue o fluxo atual (build release, Playground, `start-all.sh`).

## Abordagens consideradas

| Abordagem | Troca | Decisão |
|---|---|---|
| DuckDB embutido (ATTACH nativo, `httpfs`) | Já está no binário (MinIO); cobre só alguns bancos nativamente | Recusada pelo usuário |
| **DataFusion + drivers do `cubedriver`** | Rust, dentro do servidor, cobre todos os conectores; exige escrever a ponte driver→`TableProvider` | **Escolhida** |
| Trino | Padrão de mercado, escala muito; serviço Java à parte, configuração duplicada, sem SQLite | Descartada |
| ClickHouse como federador | Já existe na bossa; nem toda organização tem ClickHouse, cobre poucos conectores | Descartada |
| `rollup_join` do Cube | Oficial; só dados pré-agregados, exige Cube Store | Descartada |

## Como funciona

### 1. Definição do model

- `ModelTable` ganha `data_source: Option<String>` (`dataSource` no JSON).
  Ausente = a conexão do model. O JSON antigo continua válido.
- Validação: a conexão de cada tabela deve pertencer à organização dona do
  model (mesma regra que já vale para `Definition.data_source`).
- `validate_types`, Criar no banco, checagem de colunas, `read_tables` e o
  restante que hoje usa `def.data_source` passam a usar **a conexão da tabela**
  (tipos e DDL no dialeto dessa conexão; erros citam essa conexão).

### 2. Build: quando um cube é federado

- A conexão de um cube = o conjunto de conexões das tabelas que ele lê.
- Cubes ligados por `cube_joins` precisam estar no mesmo data source para o
  planner juntá-los. Regra: agrupar os cubes por componentes conexos dos
  `cube_joins`; se o componente usa **uma** conexão, todos os seus cubes saem
  como hoje; se usa **mais de uma**, todos os cubes do componente saem
  federados.
- Cube federado no YAML:
  - `data_source: <a conexão federada da organização>` (ver item 3);
  - nomes de tabela com três partes, `"<conexão>"."<schema>"."<tabela>"`, no
    `sql_table` e no SQL dos joins de tabelas;
  - o SQL dos membros (`sql`) segue o dialeto Postgres, que é o que o planner
    usa para a federação (item 4).
- Cubes de fonte `sql` (SQL escrito pelo usuário) num componente federado: o
  SQL é executado pela federação e deve usar os nomes de três partes; o editor
  avisa isso.

### 3. A conexão federada

- Cada organização tem uma conexão virtual de federação, com tipo
  `federated`, cujo nome é derivado do slug da organização (proposta:
  `<slug>__federado`). Ela não é cadastrada pelo usuário nem aparece na lista
  de conexões para editar; é resolvida pelo servidor.
- Ela conhece as conexões da organização (as mesmas que o model pode usar) e
  monta o driver de cada uma pelo `driver_factory` atual, sob demanda.
- Permissões (decisão do usuário): para consultar um cube federado, o usuário
  precisa ter acesso a **cada conexão** que esse cube lê. O RBAC já confere a
  conexão de cada membro em `enforce.rs`; para membros de um cube federado, a
  checagem passa a usar o conjunto das conexões de origem do cube (gravado no
  Build), e a falta de acesso a uma delas recusa a consulta citando a conexão.
  A conexão federada em si nunca é concedida diretamente. A federação só
  alcança conexões da organização.

### 4. O driver federado (`cubedriver::federation`)

- `FederatedDriver` implementa `Driver`. Recebe o SQL que o planner gerou e o
  executa num `SessionContext` do DataFusion.
- Catálogo: um catálogo por conexão, um schema por schema do banco e uma
  tabela por tabela, registrados de forma preguiçosa (só as tabelas que o SQL
  cita; a lista de colunas vem de `tables_schema`/`table_column_types` do
  driver de origem, com cache por consulta).
- `TableProvider` sobre um `Driver`:
  - `scan(projection, filters, limit)` gera um `SELECT` no dialeto da conexão
    de origem (com `quote_identifier`, `param` e o dialeto do
    `cubeplanner`/unparser), com só as colunas projetadas, os filtros que sabe
    traduzir e o `LIMIT` quando o DataFusion o empurra;
  - `supports_filters_pushdown` diz `Exact` para o que traduz e
    `Unsupported` para o resto (o DataFusion aplica depois);
  - lê pelo `stream` do driver quando existir, para não carregar tudo na
    memória antes do join; converte as linhas para `RecordBatch` usando os
    tipos genéricos do driver (`to_generic_type`).
- O resultado volta como `QueryResult`, como os outros drivers; a resposta do
  `/v1/load` não muda.
- Dialeto no `cubeplanner`: `federated` mapeia para o dialeto Postgres
  (`DB_TYPE_DIALECTS`).
- Limites: um pool de memória do DataFusion com teto configurável (proposta:
  `CUBEJS_FEDERATION_MEMORY_MB`, padrão 1024) e o timeout de consulta que já
  existe; ao estourar, erro claro.

### 5. Playground (editor de model)

- Adicionar tabela: a lista de tabelas agrupa por conexão (todas as conexões
  da organização), não só a do model.
- Cartão da tabela: mostra a conexão quando ela é diferente da do model
  (etiqueta no cabeçalho), e o painel de propriedades da tabela deixa trocá-la.
- Ligações entre tabelas de conexões diferentes são permitidas; o cube que as
  usa mostra que será federado (etiqueta "várias conexões").
- Criar no banco usa a conexão de cada tabela.

## Testes que o design exige

- Unitários do `TableProvider`: projeção e filtros viram o SELECT certo no
  dialeto de origem (Postgres, ClickHouse, SQLite, MySQL ao menos); filtros não
  traduzíveis ficam no DataFusion; `LIMIT` empurrado só sem join.
- Integração: um join entre SQLite e Postgres de teste (o Postgres de teste do
  projeto, `CUBE_TEST_PG_URL`) com agregação, comparado com o resultado
  calculado à mão.
- Build: model com tabelas de duas conexões gera cubes federados com nomes de
  três partes; model de uma conexão gera exatamente o YAML de hoje (teste de
  regressão).
- Componentes de `cube_joins`: um cube de uma conexão ligado a um federado vira
  federado; um isolado não.
- Erro: conexão de origem fora do ar gera erro que nomeia a conexão.
- Validação: tabela com conexão de outra organização é recusada.
- Permissão: usuário sem acesso a uma das conexões de origem tem a consulta ao
  cube federado recusada, com a conexão citada; com acesso a todas, passa.

## Decisões tomadas na revisão (chamadas do Claude, corrigíveis)

- **SQL suportado.** A federação deve executar o SQL que o planner gera no
  dialeto Postgres para os tipos de membro do model (dimensões string, number,
  time com granularidades e fuso, boolean; medidas count, count_distinct, sum,
  avg, min, max, number; filtros e segmentos). Onde o DataFusion não tiver uma
  função, registra-se uma UDF ou reescreve-se; o que não for coberto gera erro
  claro citando a função. Os testes cobrem cada granularidade de tempo.
- **Como o driver federado é montado.** O `driver_factory` reconhece o nome
  `<slug>__federado` e monta o `FederatedDriver` com as conexões da
  organização tiradas do mesmo registro RBAC que já declara as conexões
  (`declare_data_sources_from_rbac`); `federated` entra em `KNOWN_DB_TYPES`,
  na fábrica e em `DB_TYPE_DIALECTS` (dialeto Postgres), atrás da feature
  `federation`.
- **Componentes de `cube_joins`.** Recalculados em todo Build. Se uma edição
  torna um componente federado, os YAMLs dos outros cubes do componente mudam
  no Build seguinte (e voltam ao normal se deixar de ser). Um cube sem
  `cube_joins` com tabelas em duas conexões é federado.
- **Tipos.** Mapeamento pelo tipo genérico do driver para Arrow: inteiros,
  decimais (Decimal128, ou Float64 quando a precisão não couber), float, bool,
  data, timestamp (com fuso quando a origem tiver), texto. O que não tiver
  mapeamento (JSON, arrays, binários, geo) vira texto, sem falhar.
- **Memória.** Conectores sem `stream` caem em `query`; o limite é o pool de
  memória: ao estourar, a consulta falha com erro claro (sem spill na v1).
- **Conexão removida ou renomeada.** O Build falha com erro que nomeia a tabela
  e a conexão que não existe mais; o model continua abrindo no editor, com a
  tabela marcada.

## Deixado para o construtor

- A versão exata do `datafusion` compatível com `arrow` 58.
- Como traduzir filtros (unparser do DataFusion com dialeto por banco, ou
  geração própria com o `cubeplanner`), desde que os testes de dialeto passem.
- O formato do nome da conexão federada, se `<slug>__federado` colidir com
  algo existente.
- Detalhes visuais do Playground, seguindo o estilo do editor atual.
