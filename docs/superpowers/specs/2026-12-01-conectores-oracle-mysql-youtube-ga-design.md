# Conectores: Oracle, MySQL, YouTube e Google Analytics

## Por quê

O usuário pediu conectores para Oracle, MySQL, YouTube e Google Analytics
(GA4), para usar esses dados em Models como qualquer outra conexão, inclusive
em joins federados. Não detalhou os dados e deixou as escolhas comigo
("pode seguir com a sua proposta").

## Estado atual

- Oracle (`oracle`, crate `oracledb`) e MySQL (`mysql`) já existem: estão
  compilados no servidor, aparecem em `GET /v1/connectors` e no formulário
  de conexões. Nunca foram verificados ponta a ponta contra um banco real
  nesta instalação.
- YouTube e GA4 não existem. Não são bancos SQL: são APIs REST do Google, com
  OAuth, cotas e relatórios de formato fixo.
- Há um padrão pronto para fontes que não são SQL: o catálogo do MinIO, que
  materializa dados em Parquet local e os expõe por views do DuckDB, com
  renovação em segundo plano.
- O BigQuery já tem autenticação por conta de serviço do Google
  (`cubedriver/src/bigquery/auth.rs`: `ServiceAccount`, `TokenProvider`).

## Objetivos

1. **Oracle e MySQL verificados:** testes de integração do driver contra
   bancos locais em Docker (`mysql:8`, já presente, e `gvenzl/oracle-free`),
   cobrindo conexão, listagem de tabelas (`tables_schema`), consulta com
   tipos comuns (inteiro, decimal, texto, data, timestamp, nulo) e o teste de
   conexão. Corrigir o que falhar.
2. **Conector `ga4` (Google Analytics 4):** tabelas com relatórios diários da
   propriedade, via Google Analytics Data API (`runReport`):
   - `daily`: date, sessions, totalUsers, newUsers, screenPageViews,
     engagedSessions, averageSessionDuration, bounceRate, conversions
     (keyEvents), eventCount.
   - `pages`: date, pagePath, pageTitle, screenPageViews, totalUsers,
     userEngagementDuration.
   - `traffic_sources`: date, sessionSource, sessionMedium,
     sessionCampaignName, sessions, totalUsers, conversions.
   - `events`: date, eventName, eventCount, totalUsers.
   - `geo`: date, country, region, city, sessions, totalUsers.
   - `devices`: date, deviceCategory, operatingSystem, browser, sessions,
     totalUsers.
3. **Conector `youtube`:** tabelas do canal ou dos canais configurados:
   - Com chave de API (YouTube Data API v3, dados públicos): `channels`
     (snapshot: inscritos, visualizações, vídeos), `videos` (id, título,
     publicação, duração, tags) e `video_stats` (snapshot diário de
     visualizações, likes e comentários por vídeo, acumulando um registro
     por dia de coleta).
   - Com OAuth do dono do canal (opcional, YouTube Analytics API):
     `channel_daily` (views, estimatedMinutesWatched,
     averageViewDuration, subscribersGained/Lost, likes, comments, shares)
     e `video_daily` (as mesmas métricas por vídeo e dia).
4. Os dois conectores Google aparecem no formulário de conexões com logo,
   campos e instruções, e as tabelas aparecem na árvore e no editor de
   Models, consultáveis e federáveis, como as do MinIO.

## Fora do escopo

- Escrever qualquer coisa no Google (só leitura).
- Fluxo de consentimento OAuth dentro do app: o refresh token do YouTube é
  obtido fora (por exemplo no OAuth Playground) e colado na conexão.
- Relatórios GA4 personalizados pelo usuário (dimensões e métricas
  livres): ficam para depois; os seis relatórios fixos cobrem o uso comum.
- Universal Analytics (descontinuado).

## Restrições

- Testes nunca chamam o Google: servidores HTTP falsos em processo, como os
  do MinIO. Endpoints configuráveis para isso.
- Segredos (JSON da conta de serviço, chave de API, client secret, refresh
  token) nunca vão para o log.
- Respeitar cotas: renovação no máximo a cada 1 h por conexão; o GA4 busca
  os últimos 90 dias na primeira vez e depois só os últimos 3 dias
  (dados do GA4 mudam por até 72 h), mesclando por data.
- Sem bibliotecas C novas.

## Abordagens

1. **Materializar em Parquet local e consultar pelo DuckDB (escolhida).**
   Igual ao catálogo do MinIO: uma tarefa em segundo plano busca os
   relatórios e grava `<tabela>.parquet` num diretório de cache; o driver é
   um DuckDB com views sobre esses arquivos. Consultas rápidas, SQL completo,
   cotas respeitadas, e o federado funciona sem mudança. Custo: os dados
   ficam até 1 h atrasados.
2. Traduzir cada consulta SQL numa chamada de API ao vivo: dados sempre
   frescos, mas só filtros simples cabem nas APIs, cada consulta gasta cota
   e joins ficam lentos.
3. Exportar para o BigQuery (export nativo do GA4) e usar o conector
   BigQuery: exige projeto Google Cloud com faturamento e não cobre o
   YouTube.

## Como funciona (decisões minhas)

- Módulo `cubedriver/src/google/` com o código comum (cliente HTTP, token
  por conta de serviço reaproveitando o do BigQuery, token OAuth por refresh
  token, gravação de Parquet e views no DuckDB, renovação a cada 1 h com a
  versão anterior respondendo enquanto isso) e um submódulo por conector:
  `ga4` e `youtube`. Features de Cargo `ga4` e `youtube`, no conjunto
  padrão.
- Schema das tabelas: `ga4` e `youtube`.
- Cache: `CUBEJS_GOOGLE_CACHE_DIR`, padrão `<diretório do servidor>/google-cache`,
  um subdiretório por conexão (hash da configuração sem segredos).
- Configuração (variáveis `CUBEJS_DB_*` por data source, como as demais):
  - GA4: `CUBEJS_DB_GA4_PROPERTY_ID`, `CUBEJS_DB_GA4_CREDENTIALS` (JSON da
    conta de serviço, cru ou em base64), `CUBEJS_DB_GA4_DAYS` (padrão 90).
    A conta de serviço precisa ser adicionada como Leitor na propriedade.
  - YouTube: `CUBEJS_DB_YOUTUBE_API_KEY`, `CUBEJS_DB_YOUTUBE_CHANNEL_IDS`
    (lista separada por vírgula), e opcionais
    `CUBEJS_DB_YOUTUBE_CLIENT_ID`, `CUBEJS_DB_YOUTUBE_CLIENT_SECRET`,
    `CUBEJS_DB_YOUTUBE_REFRESH_TOKEN` para as tabelas de Analytics
    (somente do canal dono do token).
- Teste de conexão: GA4 pede um relatório de 1 dia; YouTube pede o canal
  configurado. Erros de permissão chegam ao usuário com a mensagem do
  Google.
- Uma falha de busca mantém o Parquet anterior e vai para o log.

## Fica com o construtor

- O tamanho das páginas e o paralelismo das chamadas, dentro das cotas.
- Os tipos exatos das colunas no Parquet.
- O layout dos logos (SVG simples).
