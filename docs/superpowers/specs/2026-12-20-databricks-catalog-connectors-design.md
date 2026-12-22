# Conectores do catálogo de ingestão do Databricks — desenho

## Intenção

O usuário pediu: "implemente todos os conectores ausentes na lista comparada". A lista é o catálogo público do
Lakeflow Connect (SaaS, bancos, arquivos, streaming, 17/12/2026) menos o que já existe. São cerca de 70 conectores:
SaaS, logs de segurança e auditoria, streaming (Kafka, RabbitMQ, Kinesis, Pub/Sub, Pulsar) e Google Cloud Storage.

## Objetivos

- Cada conector aparece em **Data Source** com logo, categoria e formulário próprio, e as tabelas dele podem ser lidas
  por SQL e por modelos, como os conectores atuais.
- Somente leitura: nenhum conector grava, confirma (ack) ou consome mensagens na origem.

## Fora do escopo

- Fazer o volume e a latência de ingestão do Databricks: os dados ficam em cache e são relidos de tempos em tempos,
  como no Salesforce.
- CDC de bancos: MySQL, PostgreSQL, SQL Server e Oracle já são conexões diretas.

## Antiobjetivos

- 70 implementações escritas à mão, cada uma do seu jeito.
- Um conector que consome a fila de outro sistema.

## Restrições

- O build é offline: só podem entrar crates que já estão no Cargo.lock. Estão lá `rskafka`, `aws-sigv4`, `hmac`,
  `jsonwebtoken`, `zip` e `flate2`.
- Não há credenciais desses serviços, então os testes usam respostas simuladas, como no PI Web API ("Não, simule").

## Abordagens

1. **Recomendada e escolhida: um motor REST genérico com um catálogo declarativo.** Um único `RestRemote` sobre o
   `FilesDriver`/`Remote` que já existe: cada tabela vira um NDJSON, o DuckDB deduz as colunas e o cache e a
   atualização são os mesmos do Salesforce. Cada conector é uma entrada de um catálogo JSON com URL base, autenticação,
   campos do formulário e tabelas (caminho, ponteiro dos registros e paginação). Só os casos que não cabem no catálogo
   ganham código próprio: assinaturas Akamai EdgeGrid e AWS SigV4, sessão do Veeva e os conectores de streaming.
2. **Um módulo `ApiSource` por conector**, como YouTube e TikTok: colunas tipadas e incremental por data, mas são de
   800 a 1.500 linhas cada, de 60 a 90 mil linhas no total. Descartada pelo tamanho.
3. **Só o catálogo na tela, marcado como "em breve"**: não entrega o que foi pedido.

## Como fica

- **Catálogo:** `cubedriver/src/files/rest/connectors.json`. A cópia do frontend,
  `src/shared/rest-connectors.json`, gera as entradas do formulário; um teste garante que as duas são iguais.
- **Tipos de autenticação:** `bearer`, `basic`, `api_key` (no cabeçalho ou na query), `oauth_client_credentials`,
  `oauth_refresh` (o refresh token girado fica no cache da conexão, como no TikTok), `google_service_account` (com
  delegação de domínio, para Google Workspace e Gmail), `edgegrid`, `sigv4` e `veeva_session`.
- **Paginação:** `none`, `next_url` (ponteiro no corpo ou cabeçalho `Link`), `cursor` (parâmetro lido de um
  ponteiro), `page`, `offset` e `body_cursor` (GraphQL: Monday.com, Wiz).
- **Variáveis:** `CUBEJS_DB_<CONECTOR>_<CAMPO>`, mais `_MAX_ROWS` (padrão 100000) e `_REFRESH_MINUTES` (padrão 60).
- **Streaming, sempre lendo sem consumir:**
  - Kafka: `rskafka`, as últimas N mensagens de cada partição, sem grupo de consumo nem commit;
  - RabbitMQ: API de gerenciamento, `get` com `ack_requeue_true`;
  - Pub/Sub: `pull` seguido de `modifyAckDeadline 0`, que libera as mensagens de volta;
  - Pulsar: `peek` da API de administração;
  - Kinesis: `GetShardIterator` e `GetRecords` assinados com SigV4.
- **GCS:** o driver S3 que já existe, com endpoint `storage.googleapis.com` e chaves HMAC.
- **Logos:** monogramas na cor de cada marca, no mesmo estilo do logo do PI.
- **Categorias:** as categorias atuais, mais "Security & audit logs" e "Streaming".

## Testes

- O motor é testado contra um servidor HTTP local, um teste por tipo de autenticação e por tipo de paginação.
- O catálogo é validado: campos obrigatórios, nomes únicos e URLs válidas.
- Cada conector passa por um teste de fumaça contra o servidor falso, que responde no formato da sua especificação.
- Não há verificação ao vivo nos serviços reais.

## Fica para quem implementar

O texto das instruções de cada formulário e a escolha das tabelas de cada conector, que devem ser as que o
Databricks descreve.
