# Conectores de mídia social e anúncios

## Por quê

Depois do GA4 e do YouTube, o usuário pediu "implemente todos" sobre a lista
que propus: Google Search Console, Meta (Páginas do Facebook + Instagram),
Meta Ads, Google Ads, LinkedIn e TikTok. O objetivo é o mesmo dos conectores
Google: ter esses dados como tabelas no Models, juntáveis entre si e com as
outras conexões (por exemplo, gasto de anúncios × sessões do GA4 × buscas do
Search Console). As escolhas de tabelas e autenticação ficaram comigo.

## Estado atual

- `cubedriver/src/google/` já é um motor genérico para APIs: `GoogleSource`
  (schema, tabelas, colunas tipadas, `fetch`, `probe`), `TableStore` (Parquet
  com `write`, `merge_by`, `merge_by_keys`, `max_date`), `GoogleDriver<S>`
  (DuckDB confinado ao diretório da conexão, views vazias tipadas antes da
  primeira busca, renovação em segundo plano com TTL e espera após falha,
  `health_check` local, `test_connection` com limite de 30 s) e
  `RefreshTokenProvider` (OAuth2 por refresh token, genérico).
- O nome "google" não serve mais para o motor.

## Objetivos

1. **Motor genérico:** mover o motor para `cubedriver/src/api/` (`ApiSource`,
   `ApiDriver`, `TableStore`, `auth`), com `ga4` e `youtube` passando a usá-lo
   sem mudar comportamento. Cache em `CUBEJS_API_CACHE_DIR` (aceita também o
   antigo `CUBEJS_GOOGLE_CACHE_DIR`), padrão `<diretório do servidor>/api-cache`.
   Cada fonte define o seu TTL de renovação (hoje fixo em 1 h).
2. **`searchconsole`** (Google Search Console, conta de serviço, escopo
   `webmasters.readonly`, site configurado): `daily` (date, clicks,
   impressions, ctr, position), `queries` (date, query, …), `pages` (date,
   page, …), `countries` (date, country, …), `devices` (date, device, …).
   90 dias na primeira busca (máx. 480), depois a partir da data mais nova
   menos 3 dias. Renovação a cada 6 h.
3. **`meta`** (Páginas do Facebook + Instagram Business, Graph API, token de
   usuário do sistema ou de longa duração): `pages` (snapshot: id, nome,
   fan_count, followers_count), `page_daily` (date, page_id, uma coluna por
   métrica), `page_posts` (id, page_id, created_time, message, permalink,
   reações, comentários, compartilhamentos), `ig_accounts` (snapshot:
   followers_count, follows_count, media_count), `ig_daily` (date,
   ig_user_id, métricas diárias), `ig_media` (id, timestamp, media_type,
   caption, permalink, like_count, comments_count e métricas de insights).
   As listas de métricas são configuráveis, com um padrão; como a Meta
   descontinua métricas com frequência, uma métrica recusada como inválida
   sai da lista daquela busca com um aviso no log, e as demais continuam.
   Renovação a cada 6 h.
4. **`metaads`** (Meta Marketing API, mesmo tipo de token, contas
   `act_…`): `campaigns`, `adsets`, `ads` (snapshot: ids, nomes, status,
   objetivo, orçamentos) e `insights_daily` (date, account_id, campaign_id,
   adset_id, ad_id, impressions, reach, clicks, spend, cpc, cpm, ctr,
   conversions e conversion_value a partir de `actions`/`action_values` de
   tipos configuráveis). Janela de atribuição: rebusca os últimos 28 dias.
   Renovação a cada 6 h.
5. **`googleads`** (Google Ads API, OAuth do usuário + developer token +
   customer id, `login-customer-id` opcional, GAQL por `searchStream`):
   `campaigns` (snapshot), `campaign_daily`, `ad_group_daily`,
   `keyword_daily` (date, ids, nomes, impressions, clicks, cost (micros ÷
   10⁶), conversions, conversions_value). Rebusca os últimos 14 dias.
   Renovação a cada 6 h.
6. **`linkedin`** (LinkedIn Marketing API, token OAuth com refresh opcional,
   organização e contas de anúncio opcionais, cabeçalho `LinkedIn-Version`
   configurável): `organizations` (snapshot: id, nome, seguidores),
   `page_daily` (date, org, impressões, cliques, likes, comentários,
   compartilhamentos, engajamento), `follower_daily` (ganhos orgânicos e
   pagos por dia), `ad_campaigns` (snapshot) e `ad_daily` (date,
   campaign_id, impressions, clicks, cost, conversions). Renovação a cada 6 h.
7. **`tiktok`** (TikTok Business API v1.3, `Access-Token`, advertiser ids):
   `campaigns` (snapshot), `ad_daily` (date, campaign_id, adgroup_id, ad_id,
   spend, impressions, clicks, reach, conversions, video_play_actions,
   video_watched_2s/6s). Opcional, com token de conta Business e refresh:
   `account_daily` (seguidores, visualizações de perfil, visualizações de
   vídeo) e `videos` (id, criação, legenda, visualizações, likes,
   comentários, compartilhamentos). Rebusca os últimos 7 dias. Renovação a
   cada 6 h.
8. Cada conector aparece no formulário de conexões com logo, campos (os
   secretos mascarados) e instruções curtas de onde obter cada credencial.

## Fora do escopo

- Fluxos de consentimento OAuth dentro do app (tokens são colados).
- Escrever nas plataformas (publicar, editar campanhas).
- X/Twitter, Pinterest, Reddit.
- Relatórios personalizados livres (só os fixos acima, com métricas
  configuráveis onde dito).

## Restrições (as mesmas do GA4/YouTube)

- Testes nunca chamam as plataformas: servidores HTTP falsos em processo;
  toda URL base e versão de API é configurável.
- Segredos nunca vão para log, erro ou `Debug`; o cache de cada conexão
  depende de uma impressão digital das credenciais.
- A verificação de saúde nunca chama a plataforma; o teste de conexão chama,
  com limite de 30 s.
- Uma busca que falha mantém os dados anteriores; a falha de uma conta ou
  página não derruba as outras da mesma tabela.
- Paginação completa (cursores `paging.next`, `pageToken`, `page`/`page_size`,
  `start`/`count`), sem linhas duplicadas.
- Respeitar limites de taxa: no máximo 4 chamadas simultâneas por conexão;
  429 ou erro de limite → espera e repete até 3 vezes, depois falha aquela
  parte.
- Sem bibliotecas C novas.

## Abordagens

1. **Um conector por plataforma sobre o motor comum (escolhida).** Cada um
   implementa `ApiSource`; o motor cuida de cache, views, renovação,
   isolamento e saúde. Pouco código por conector e comportamento igual em
   todos.
2. Um conector genérico "REST para tabela" configurado por JSON: flexível,
   mas cada plataforma tem autenticação, paginação e regras de métricas
   próprias; a configuração viraria código.
3. Usar um serviço externo de ELT (Airbyte, Fivetran) e ler do banco de
   destino: mais conectores prontos, mas exige outro sistema para operar.

## Fica com o construtor

- Listas padrão de métricas por plataforma, dentro do descrito.
- Tipos exatos das colunas; nomes de colunas em snake_case.
- Logos SVG simples.
