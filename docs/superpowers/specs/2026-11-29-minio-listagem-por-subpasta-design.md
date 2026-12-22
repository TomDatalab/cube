# Listagem do catálogo por subpasta, com o catálogo crescendo durante a montagem

## Por quê

A pasta `das-dts/gdr` nunca vira catálogo: a construção lista a pasta inteira
com um único `ListObjectsV2` recursivo (sem delimitador), e uma página dessa
listagem leva mais de 10 min nesse MinIO (`request has timed out ... after
600s`). Pastas grandes que montam levam de 10 a 20 min, e a tabela só aparece
no fim. O usuário pediu a listagem por subpasta e "a mais dinâmica possível":
a tabela deve aparecer e crescer enquanto a pasta é lida.

## Objetivos

- A construção de um catálogo lista a pasta um nível por vez (delimitador
  `/`): cada subpasta é uma listagem própria, paginada, e várias subpastas
  são listadas ao mesmo tempo. Nenhuma chamada pede a árvore inteira.
- Os cabeçalhos começam a ser lidos assim que as primeiras páginas chegam,
  não depois da listagem toda.
- O catálogo é publicado durante a montagem: o Parquet é regravado de tempos
  em tempos com o que já foi lido, mais as linhas do índice anterior ainda
  não vistas nesta listagem (presume-se que continuam lá). A tabela aparece
  na primeira publicação e cresce até a final, que é exata.
- O log mostra o andamento da listagem (subpastas e arquivos vistos).
- Tudo o que o catálogo já garante continua: incremental por ETag, limite de
  arquivos, checkpoint do índice, erros por arquivo em `header_error`, falha
  da listagem deixa o catálogo anterior como estava.

## Fora do escopo

- A listagem da árvore (pastas de primeiro nível e amostra), que já é
  rápida.
- Escrever no bucket do usuário.

## Abordagens

1. **Caminhada por níveis com fila de prefixos e páginas em paralelo
   (escolhida).** Uma fila de prefixos; até 8 páginas em voo; cada página
   devolve arquivos (que seguem para a leitura) e subprefixos (que entram na
   fila) e, se truncada, volta à fila com o token. Concorrência no nível da
   página, então uma subpasta enorme não segura as outras.
2. Uma tarefa por subpasta de primeiro nível, cada uma recursiva sem
   delimitador: menos chamadas, mas uma subpasta funda repete o problema da
   `gdr`.
3. Só aumentar o timeout: já tentado (600 s) e não resolve.

## Decisões (minhas)

- 8 páginas de listagem ao mesmo tempo por montagem.
- Publicação logo na primeira linha lida, para a tabela aparecer cedo, e
  depois no máximo a cada 30 s enquanto houver leituras novas. A final
  substitui tudo.
- Com o limite de arquivos atingido, quais arquivos ficam depende da ordem de
  chegada das páginas (não é mais "os primeiros em ordem de chave"); o log
  avisa como hoje.
- O catálogo final continua em ordem de chave.
