# Catálogo de arquivos no MinIO, com metadados do cabeçalho

## Por quê

O bucket `das-dts` da bossa guarda dados DAS/DTS em SEG-Y (`.sgy`), HDF5
(`.h5`), TDMS (`.tdms`) e `.dat`, mais `.mat`, `.pdf` e `.zip` em `porotomo`.
O conector MinIO só lê Parquet, CSV, JSON, Delta e Iceberg, então nenhuma
pasta vira tabela e a conexão aparece vazia. O usuário quer montar cubos sobre
esses dados: inventário e cobertura (quantos arquivos, de quando a quando, com
qual taxa de amostragem, quantos canais, de qual equipamento).

## Objetivos

- Toda pasta de primeiro nível sem dados tabulares vira uma tabela-catálogo,
  com o mesmo nome da pasta e uma linha por arquivo, em qualquer profundidade.
- Colunas de arquivo: `path`, `file_name`, `extension`, `size_bytes`,
  `last_modified`, `format`.
- Colunas do cabeçalho, as mesmas para todos os formatos e nulas quando não se
  aplicam: `start_time`, `end_time`, `duration_s`, `sample_rate_hz`,
  `samples_per_trace`, `channel_count`, `channel_spacing_m`, `gauge_length_m`,
  `instrument`, `header_json` (todos os atributos lidos, como JSON) e
  `header_error` (por que o cabeçalho não pôde ser lido).
- Formatos com cabeçalho: SEG-Y (cabeçalho textual + binário + primeiro
  cabeçalho de traço), TDMS (lead-in e metadados do primeiro segmento:
  propriedades de raiz, grupo e canais) e HDF5 (atributos da raiz e dos grupos
  de aquisição no padrão PRODML/DAS, e a forma do dataset de dados brutos).
- `.dat`, `.mat`, `.pdf`, `.zip` e o resto: só as colunas de arquivo.
- O catálogo aparece na árvore e no editor de Models como qualquer tabela, e
  pode ser consultado, juntado e federado.

## Fora do escopo

- Ler as amostras do sinal.
- Escrever qualquer coisa no bucket do usuário.
- Catálogo de pastas que já são tabelas (Parquet etc.): continuam como hoje.

## Restrições

- Um bucket grande leva minutos para listar inteiro e ler milhares de
  cabeçalhos: o catálogo não pode ser montado durante uma requisição.
- Ler um cabeçalho é baixar só um trecho do arquivo (GET com `Range`), nunca o
  arquivo inteiro: há arquivos de centenas de MB.
- Sem bibliotecas C novas.

## Abordagens

1. **Catálogo materializado em Parquet local (escolhida).** Uma tarefa em
   segundo plano lista cada pasta, lê os cabeçalhos dos arquivos novos ou
   mudados (por ETag) e grava `<pasta>.parquet` num diretório de cache local;
   a tabela é uma view do DuckDB sobre esse arquivo. Consultas são rápidas e o
   trabalho é incremental. Custo: um diretório de cache no servidor.
2. Catálogo em memória, recriado em cada driver: simples, mas cada requisição
   inseriria milhares de linhas no DuckDB, e um reinício perde tudo.
3. Catálogo gravado no próprio bucket: compartilhado entre servidores, mas
   escreve no bucket do usuário, o que ele não pediu.

## Como funciona

- Cache: `CUBEJS_MINIO_CATALOG_DIR`, padrão `<diretório do servidor>/minio-catalog`,
  com um subdiretório por servidor+chave+bucket (hash) e, dentro, um Parquet
  por pasta e um índice de ETags para o incremental.
- Construção: na mesma renovação da listagem (5 min, a antiga responde
  enquanto isso). A primeira vez de uma pasta grande pode levar minutos; até
  terminar, a pasta não aparece (ou aparece a versão anterior). Erros de um
  arquivo vão para `header_error`, não derrubam a pasta.
- Leituras de cabeçalho em paralelo (16 por vez), com limite de arquivos por
  pasta `CUBEJS_MINIO_CATALOG_MAX_FILES` (padrão 200000); acima disso a
  pasta é catalogada até o limite e o log avisa.
- HDF5: crate Rust puro (`hdf5-reader` ou equivalente) sobre um leitor com
  `Range` e cache de blocos; SEG-Y e TDMS: leitores próprios, pequenos.
- Na árvore e no editor, o catálogo é uma tabela comum do schema do bucket.

## Fica com o construtor

- A escolha do crate HDF5 entre os de Rust puro, desde que leia só por
  trechos.
- Os nomes exatos de atributos de cada fabricante (Silixa iDAS/Carina, OOI,
  OptaSense) mapeados para as colunas comuns; o resto vai em `header_json`.
- O tamanho dos blocos lidos e o formato do índice de ETags.
