# Conectores: Google Business Profile, Threads, WhatsApp Business, Pinterest e Microsoft Ads

## Por quê

Depois dos conectores de mídia social e anúncios, propus mais cinco e o
usuário respondeu "implemente todos". O objetivo é o mesmo: ter esses dados
como tabelas no Models, juntáveis entre si e com as demais conexões (por
exemplo, buscas no Maps × sessões do GA4, conversas no WhatsApp × gasto em
anúncios). As escolhas de tabelas e autenticação ficaram comigo.

## Estado atual

- O motor genérico `cubedriver/src/api/` já cuida de cache Parquet por
  entidade, views no DuckDB confinado e só leitura, renovação em segundo
  plano, portão de credencial por entidade (`entities`, `verify_entity`,
  `credential_fingerprint`, `entity_scope`, `denies_access`, `legacy_rows`),
  limite de 4 chamadas e repetição em limite de taxa (`api::http`), OAuth por
  refresh token (`api::auth`) e guarda de refresh token rotacionado fora do
  alcance do DuckDB (`.secrets/`, usado pelo TikTok).
- `api/meta/` já tem o cliente da Graph API (versão padrão v26.0, paginação,
  códigos de erro e de limite da Meta).

## Objetivos

1. **`gbp`** (Google Business Profile; OAuth do usuário com client id,
   client secret e refresh token, escopo `business.manage`; contas e locais
   descobertos ou configurados):
   - `locations` (snapshot: id, conta, nome, endereço, categoria principal,
     telefone, site);
   - `location_daily` (date, location_id, impressões busca/Maps
     desktop/mobile, ligações, rotas, cliques no site, conversas, reservas)
     via Business Profile Performance API;
   - `search_keywords_monthly` (mês, location_id, termo, impressões);
   - `reviews` (id, location_id, nota, comentário, criação, atualização,
     resposta) via My Business API v4.
   Rebusca os últimos 7 dias (os dados chegam com atraso de alguns dias).
   Primeira busca 540 dias (o máximo da API é cerca de 18 meses).
2. **`threads`** (Threads API, token de longa duração de 60 dias, renovado
   automaticamente e guardado como o do TikTok):
   - `profile` (snapshot: id, username, seguidores);
   - `user_daily` (date, views, likes, replies, reposts, quotes);
   - `posts` (id, timestamp, media_type, text, permalink, views, likes,
     replies, reposts, quotes, shares).
3. **`whatsapp`** (WhatsApp Business Platform pela Graph API, token de
   usuário do sistema, WABA ids):
   - `phone_numbers` (snapshot: id, número exibido, nome verificado,
     qualidade, limite de mensagens);
   - `message_daily` (date, waba, número, mensagens enviadas e entregues);
   - `pricing_daily` (date, waba, país, categoria de preço, volume, custo);
   - `templates` (snapshot: id, nome, idioma, categoria, status);
   - `template_daily` (date, template_id, enviadas, entregues, lidas,
     cliques).
4. **`pinterest`** (API v5, OAuth com refresh token):
   - `user_daily` (date, impressões, salvamentos, cliques no pin, cliques
     de saída, engajamento);
   - `pins` (snapshot: id, criação, título, link, board);
   - `ad_accounts` e `campaigns` (snapshot);
   - `campaign_daily` (date, campaign_id, gasto, impressões, cliques,
     conversões, valor das conversões, moeda). Gasto em micro → unidade.
   Tabelas de anúncios ficam vazias se não houver conta de anúncios.
5. **`microsoftads`** (Microsoft Advertising API v13, OAuth Microsoft com
   refresh token + developer token + customer id + account ids):
   - `campaigns` (snapshot);
   - `campaign_daily` e `keyword_daily` (date, ids, nomes, impressões,
     cliques, gasto, conversões, receita, moeda) por relatório assíncrono
     (enviar, consultar até pronto, baixar zip com CSV).
   Rebusca os últimos 14 dias.
6. Cada conector aparece no formulário de conexões com logo, campos (os
   secretos mascarados) e instruções curtas de onde obter cada credencial,
   e passa pelo portão de credencial do motor como os demais.

## Fora do escopo

- Fluxos de consentimento OAuth dentro do app (tokens são colados).
- Enviar mensagens, publicar posts, responder avaliações, editar campanhas.
- Conteúdo de conversas do WhatsApp (só métricas agregadas).
- Amazon Ads, Mercado Ads, X, Reddit, Snapchat, Kwai.

## Restrições

As mesmas do plano anterior (testes só com servidores falsos, URL base e
versão configuráveis, segredos fora de log/erro/Debug, `health_check` local,
`test_connection` com 30 s, falha mantém os dados anteriores, falha de uma
entidade não derruba as outras, 4 chamadas simultâneas, repetição em limite
de taxa, renovação a cada 6 h, sem bibliotecas C novas), mais:

- Toda entidade (local, perfil, WABA, conta de anúncio) passa pelo portão de
  credencial com uma leitura leve própria.
- Refresh tokens que a plataforma rotaciona (Threads, Pinterest, Microsoft)
  são guardados como o do TikTok, fora do diretório que o DuckDB lê.

## Abordagens

1. **Um conector por plataforma sobre o motor comum (escolhida).** Igual aos
   anteriores; reaproveita o cliente da Meta para o WhatsApp e o OAuth
   genérico para Google, Pinterest e Microsoft.
2. Um conector "Meta" único com WhatsApp e Threads dentro: menos entradas no
   formulário, mas tokens e permissões diferentes (Threads usa outro
   domínio e outro token) misturariam o portão de credencial.
3. Serviço externo de ELT: mesmo motivo de antes; outro sistema para operar.

## Fica com o construtor

- Listas exatas de métricas e tipos das colunas, a partir da documentação
  atual de cada API (confirmar endpoints e nomes antes de escrever os
  testes).
- Logos SVG simples.
