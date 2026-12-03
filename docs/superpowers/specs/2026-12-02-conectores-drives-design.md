# Conectores de arquivos na nuvem: Google Drive, OneDrive e Dropbox

## Por quê

O usuário pediu "implemente também onedrive, google drive, Dropbox". Esses
serviços guardam arquivos, não tabelas, como o MinIO. O uso esperado é o
mesmo do MinIO: planilhas e arquivos de dados que a equipe mantém numa pasta
compartilhada viram tabelas no Models, juntáveis com as outras conexões. As
escolhas ficaram comigo.

## Estado atual

- O MinIO já dá forma de tabela a pastas: `minio/layout.rs` classifica os
  arquivos de uma pasta (`classify`: Parquet, CSV/TSV, JSON/NDJSON,
  comprimidos ou não, partições Hive, arquivos ocultos ignorados) e cria uma
  view do DuckDB por pasta. Lá o DuckDB lê direto do S3 (`httpfs`).
- Google Drive, OneDrive e Dropbox não têm acesso que o DuckDB entenda; é
  preciso baixar os arquivos.
- O motor `api/` já tem: cache por entidade, DuckDB confinado e só leitura
  (`readonly.rs`), portão de credencial por entidade (`gate.rs`), HTTP com
  4 chamadas e repetição em limite de taxa, OAuth por refresh token
  (`auth.rs`, conta de serviço Google) e guarda de tokens rotacionados fora
  do alcance do DuckDB (`secrets.rs`).

## Objetivos

O usuário corrigiu o primeiro desenho: "apenas devemos conectar para listar
os arquivos e deixar o usuário escolher, não quero o mesmo comportamento do
minio". Então nada vira tabela sozinho.

1. **Listar.** A conexão só autentica e lista. Um endpoint do servidor
   devolve o conteúdo de uma pasta do serviço (pastas e arquivos: id, nome,
   tipo, tamanho, data de modificação, e se o formato é legível como
   tabela), com paginação, a partir da raiz do drive (ou de uma pasta raiz
   opcional configurada).
2. **Escolher.** Na página da conexão (Data Sources), um botão "Escolher
   arquivos" abre um navegador de arquivos: navegação por pastas com trilha
   (breadcrumb), busca por nome na pasta atual, caixas de seleção só nos
   formatos legíveis, e a lista dos já escolhidos. Salvar grava a seleção
   na configuração da conexão (`CUBEJS_DB_<TIPO>_FILES`, lista JSON de
   `{id, name}`), pelo mesmo caminho que hoje salva as configurações.
3. **Só os escolhidos viram tabelas.** Schema = tipo (`gdrive`, `onedrive`,
   `dropbox`). Cada arquivo escolhido é baixado para o cache da conexão e
   vira uma tabela com o nome do arquivo saneado (sem extensão); planilhas
   (Excel `.xlsx`/`.xlsm`/`.xls`, OpenDocument `.ods`, Google Sheets
   exportado como xlsx) viram uma tabela por aba (`<arquivo>__<aba>`, ou só
   `<arquivo>` com uma aba), convertidas em Parquet na cópia, primeira linha
   como cabeçalho, tipos inferidos por coluna. CSV/TSV, Parquet e
   JSON/NDJSON (comprimidos ou não) são lidos pelo DuckDB.
4. **Atualizar.** A cada renovação (15 min, configurável) o conector lê os
   metadados só dos arquivos escolhidos e baixa de novo os que mudaram
   (versão/etag/hash). Um arquivo escolhido que foi apagado ou perdeu o
   acesso mantém a última cópia e aparece com aviso; um arquivo tirado da
   seleção some das tabelas e sua cópia é apagada.
5. **Conectores:**
   - **`gdrive`**: conta de serviço (arquivos compartilhados com o e-mail
     dela) ou OAuth com refresh token; escopo `drive.readonly`; drives
     compartilhados suportados; lista "Meu Drive", "Compartilhados comigo"
     e drives compartilhados.
   - **`onedrive`**: Microsoft Graph; OAuth delegado com refresh token
     (rotacionado) ou credenciais de aplicativo para OneDrive for
     Business/SharePoint (drive por id).
   - **`dropbox`**: refresh token + app key/secret; contas de equipe com
     `Dropbox-API-Path-Root` opcional.
6. Cada conector aparece no formulário de conexões com logo, campos (os
   secretos mascarados) e instruções curtas.

## Fora do escopo

- Escrever no serviço (upload, apagar, mover).
- Documentos de texto, PDFs, imagens (ignorados, contados no log).
- Google Docs/Slides; só Sheets entre os formatos nativos do Google.
- Box, iCloud, S3 da AWS (este já pelo MinIO).

## Restrições

- As do motor `api/` (testes só com servidores falsos, URLs configuráveis,
  segredos fora de log/erro/Debug/URL, `health_check` local,
  `test_connection` com 30 s, falha mantém a cópia anterior, 4 chamadas,
  repetição em limite de taxa, portão de credencial: cada arquivo
  escolhido é uma entidade, checada pela leitura dos seus metadados).
- O endpoint de listagem só atende quem pode editar aquela conexão, e
  nunca devolve segredos..
- **Disco:** limite por arquivo escolhido (`…_MAX_FILE_MB`, padrão 1024);
  o navegador mostra o tamanho e recusa escolher acima do limite. Escrita
  atômica (arquivo temporário + rename), nunca cópia pela metade visível.
- Nomes de tabela saneados (minúsculas, `[a-z0-9_]`, sem colisão); nomes de
  arquivo do serviço nunca viram caminho fora do diretório da entidade.
- Sem bibliotecas C novas (leitor de planilhas puro Rust, ex.: `calamine`).

## Abordagens

1. **Listar e o usuário escolher; só os escolhidos são copiados e viram
   tabelas (escolhida, pedida pelo usuário).** Pouco disco e poucas
   chamadas; o usuário controla o que entra no Models.
0. (Descartada pelo usuário) espelhar a pasta inteira como o MinIO.
2. Ler sob demanda por HTTP a cada consulta: sem disco, mas cada consulta
   baixa tudo de novo, e os serviços limitam chamadas.
3. Sincronizar para o MinIO e usar o conector MinIO: reaproveita tudo, mas
   escreve no bucket do usuário (proibido) ou exige outro bucket.

## Fica com o construtor

- Tipos inferidos das planilhas e regras de cabeçalho vazio/duplicado.
- Logos SVG simples.
