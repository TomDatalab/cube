# Mapas no editor de dashboards (mapcn / MapLibre)

## Intenção

Novos tipos de visual no editor de dashboards do Playground que desenham os
dados num mapa, usando os componentes do mapcn (https://www.mapcn.dev, MIT),
que são copiados para o projeto e rodam sobre o MapLibre GL. O usuário pediu
para começar direto com uma proposta; as decisões abaixo são minhas.

## O que os dados permitem hoje

Os modelos do servidor local não têm latitude/longitude nem dimensões `geo`;
têm nomes: `users.country`, `users.city`, `fatos.regiao` (regiões do Brasil).
Por isso há dois tipos:

| Visual | Poços | Desenho |
|---|---|---|
| **Filled map** (`filledMap`) | Location (dimensão, obrigatória, 1) · Values (medida, obrigatória, 1) | Países do mundo ou estados do Brasil coloridos numa escala da cor da paleta (claro → escuro) pelo valor. Casa por nome em inglês ou português, ISO‑2/ISO‑3, sigla da UF ou nome da região do Brasil (Norte, Nordeste, Centro-Oeste, Sudeste, Sul: todos os estados da região levam o valor dela). Tooltip com nome e valor. |
| **Map** (`pointMap`) | Latitude (qualquer campo, obrigatório, 1) · Longitude (qualquer, obrigatório, 1) · Size (medida, opcional) · Legend (dimensão, opcional) · Details (dimensão, opcional) | Um círculo por linha, raio pela medida Size, cor pela Legend (paleta), rótulo/tooltip pelo Details. Agrupamento opcional (clusters do MapLibre). Enquadra os pontos ao carregar. |

## Decisões

- **mapcn copiado** para `src/components/ui/map.tsx` com o aviso MIT; a única
  dependência nova é `maplibre-gl` **6.19.0** (fixa; a 6.21 saiu hoje).
- **Worker do MapLibre servido pelo próprio build** (import `?url` do Vite),
  não do unpkg: o Playground roda em IP de LAN e não deve depender de CDN.
- **Fundo do mapa:** tiles da CARTO (sem chave), claro/escuro conforme o tema.
  Opção de Format **Basemap: Map | None**; "None" não usa a internet (só as
  áreas/pontos sobre fundo vazio). O mapa preenchido funciona sem internet com
  "None" porque as fronteiras vêm embutidas.
- **Fronteiras embutidas**, carregadas sob demanda (chunk separado):
  Natural Earth 1:110m países (domínio público, só nome/nome PT/ISO) e malha
  do IBGE dos estados (qualidade mínima) com nome e sigla.
- **Escopo do mapa preenchido:** Format **Region: Auto | World | Brazil**;
  Auto escolhe Brazil se a maioria dos nomes casar com estados/regiões.
- **Format** dos mapas: Title, Tooltip, Colors (paleta), Basemap; Filled map:
  Region; Map: Clusters (on/off), bubble size max.
- **Miniaturas e galeria:** ícones e thumbnails dos dois tipos.
- **Testes:** WebGL não roda no jsdom; a lógica é pura e testada (casamento de
  nomes, linhas → GeoJSON, escala de cor, limites do enquadramento). Os dois
  mapas ficam fora da matriz de gráficos recharts e do teste de efeitos do
  Format, com o motivo escrito no teste; uma verificação no navegador (mock)
  confirma que desenham.

## Fora do escopo

Mapa de calor (o mapcn não tem), rotas/arcos, geocodificação de cidades por
nome, outras divisões (municípios).
