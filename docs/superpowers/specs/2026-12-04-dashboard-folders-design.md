# Pastas de dashboards com acesso por pasta (RBAC)

## Intenção

Na página Dashboards do Playground (Data Explorer → Dashboards), os dashboards
de um workspace são uma lista plana, e o acesso vale para o workspace inteiro:
quem tem `read_objects` lê todos e quem tem `write_objects` edita todos. O pedido:
clicar com o botão direito no workspace para criar pastas que organizam os
dashboards, com as pastas dentro do RBAC e Roles e Rules delimitando o acesso
a elas.

Roles (da organização, com permissões) e Rules (do workspace, com membros
usuários e grupos) já existem, nas abas Roles e Rules da Administração. A
peça nova é a pasta como alvo de acesso: uma Rule pode valer numa pasta em
vez do workspace inteiro, e uma pasta pode ser restrita.

## Objetivos

- Pastas e subpastas dentro de um workspace; um dashboard fica na raiz do
  workspace ou em uma pasta.
- Menu de contexto (botão direito) no workspace, na pasta e no dashboard.
- Pasta **restrita**: só quem tem uma Rule nela (ou numa pasta acima dela,
  dentro da mesma cadeia restrita) e quem gerencia o workspace a vê.
- Rules com escopo de pasta, usando as Roles que já existem
  (`read_objects`, `write_objects`, `manage`; as outras permissões da Role não
  se aplicam a pasta).
- O servidor decide; a interface só esconde o que o usuário não pode fazer.

## Fora do escopo

- Outros tipos de objeto além de dashboards na interface (a API vale para
  qualquer objeto do workspace).
- Arrastar e soltar (mover é pelo menu "Mover para…").
- Negar acesso explicitamente (o modelo só concede; restringir é marcar a
  pasta como restrita).

## Anti-objetivos

- Ninguém perde acesso que tem hoje: workspaces sem pastas se comportam
  exatamente como antes, e uma pasta nova não é restrita.
- Uma pasta restrita nunca vaza: nem nome, nem dashboards, nem contagem para
  quem não a pode ler (404 como para objetos).

## Modelo (SpiceDB, `rust/cube/cubeserver/rbac/schema.zed`)

```zed
definition workspace {
    ...
    // Regras com escopo de uma pasta: seus membros veem o workspace (para
    // chegar à pasta), sem ler os objetos dele.
    relation folder_rule: rule
    permission view = viewer + viewer_rule->members + rule->view + folder_rule->members + edit
    ...
}

definition folder {
    // Sempre: o workspace da pasta (quem o gerencia gerencia a pasta).
    relation workspace: workspace
    // Pasta aberta de primeiro nível: herda do workspace.
    relation inherit_workspace: workspace
    // Pasta aberta dentro de outra: herda da pasta-mãe.
    relation inherit_folder: folder
    // Regras com escopo desta pasta.
    relation rule: rule

    permission manage = workspace->manage + rule->manage + inherit_folder->manage
    permission write = inherit_workspace->write_objects + inherit_folder->write + rule->write_objects + manage
    permission read = inherit_workspace->read_objects + inherit_folder->read + rule->read_objects + write
}

definition object {
    relation workspace: workspace   // objeto na raiz do workspace
    relation folder: folder         // objeto numa pasta (no lugar de workspace)
    permission read = workspace->read_objects + folder->read
    permission write = workspace->write_objects + folder->write
}
```

- Pasta aberta: `folder#workspace@ws` + (`inherit_workspace@ws` na raiz ou
  `inherit_folder@mãe` dentro de outra).
- Pasta restrita: só `folder#workspace@ws` (sem herança). Regras dela e o
  `manage` do workspace concedem. Suas subpastas abertas herdam dela.
- Objeto na raiz: `object#workspace@ws` (como hoje). Numa pasta:
  `object#folder@folder` e nenhum `object#workspace`. Mover troca as duas
  relações numa única escrita.
- `rbac/fake.rs` espelha essas definições (é o `Authz` dos testes).

## Postgres (`rbac/migrations.sql`, idempotente)

```sql
CREATE TABLE IF NOT EXISTS folders (
    id uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    parent_id uuid REFERENCES folders (id),
    name text NOT NULL,
    restricted boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by text NOT NULL
);
CREATE INDEX IF NOT EXISTS folders_workspace_idx ON folders (workspace_id);
ALTER TABLE objects ADD COLUMN IF NOT EXISTS folder_id uuid REFERENCES folders (id);
ALTER TABLE rules ADD COLUMN IF NOT EXISTS folder_id uuid REFERENCES folders (id);
```

Nomes de pasta: os de `resource_name`; únicos entre irmãs (mesmo workspace e
mesma mãe) — 409 se repetir.

## API

Todas sob o `base` do servidor (`/cube`), JSON, erros como os demais handlers.

| Método e caminho | Quem | Corpo / resposta |
|---|---|---|
| `GET /v1/workspaces/:id/folders` | `view` no workspace | `{folders: [{id, workspaceId, parentId, name, restricted, canWrite, canManage, createdAt, createdBy}]}` — só as pastas que o usuário lê (`lookup_resources folder read`). Uma pasta cuja mãe ele não lê vem com `parentId` da mãe mesmo assim; o cliente a mostra no primeiro nível. |
| `POST /v1/workspaces/:id/folders` | `write_objects` no workspace (raiz) ou `write` na mãe | `{name, parentId?, restricted?}` → 201 com a pasta. Restrita só com `manage` no workspace ou na mãe (senão 403). |
| `PATCH /v1/folders/:id` | `write` na pasta para `name`; `manage` na pasta para `restricted`; mover (`parentId`, `null` = raiz) pede `manage` na pasta e `write` no destino | `{name?, parentId?, restricted?}` → a pasta. Mover para dentro de si mesma ou de uma descendente: 400. |
| `DELETE /v1/folders/:id` | `manage` na pasta | 204. Só vazia (sem subpastas nem objetos): senão 409 "A pasta não está vazia". Remove as regras dela (linhas e relações). |
| `GET /v1/workspaces/:id/objects?type=` | `view` no workspace | Como hoje, mais `folderId` em cada objeto e `canWrite` **por objeto**; só os objetos que o usuário lê (`lookup_resources object read`). `canWrite` do topo continua: `write_objects` no workspace (pode criar na raiz). |
| `POST /v1/workspaces/:id/objects` | `write_objects` no workspace, ou `write` na pasta se `folderId` | Aceita `folderId` opcional. |
| `PUT /v1/objects/:id/folder` | `write` no objeto e `write` no destino (`write_objects` do workspace para a raiz) | `{folderId: uuid \| null}` → metadados. A pasta tem de ser do mesmo workspace (400). |
| `GET /v1/objects/:id` etc. | inalterado | metadados ganham `folderId`. |

Rules: `NewRule` e `RulePatch` aceitam `folderId` (pasta do workspace da
regra). Com `folderId`: exige `manage` na pasta (em vez de no workspace), a
regra precisa de uma Role (`roleId`, ou `role` resolvida para a role padrão),
e as relações são `folder#rule@rule`, `workspace#folder_rule@rule`,
`rule#role@role` e `organization#rule@rule` — nunca `workspace#rule@rule`.
Trocar o `folderId` de uma regra reescreve essas relações. Listagens e a view
da regra devolvem `folderId` e `folderName`.

## Interface (packages/cubejs-playground)

Página `pages/Explorer/DashboardsPage.tsx` (lista por organização →
workspace):

- Cada workspace mostra uma árvore: pastas (ícone de pasta, recolhíveis,
  ordem alfabética, cadeado quando restrita) e dentro delas os dashboards;
  os dashboards sem pasta ficam abaixo das pastas.
- Botão direito no **workspace**: Novo dashboard, Nova pasta, Importar.
- Botão direito na **pasta**: Novo dashboard aqui, Nova subpasta, Renomear,
  Restringir acesso / Abrir acesso, Acesso… (lista as regras da pasta e
  cria uma — descrição, tipo, Role — usando a API de Rules), Excluir.
- Botão direito no **dashboard**: Abrir, Mover para… (escolhe pasta ou raiz).
- Itens que o usuário não pode usar não aparecem (`canWrite`/`canManage`).
- O menu também abre pelo teclado (Shift+F10 / tecla Menu) e fecha com Esc.
- O menu de contexto usa o componente de menu já usado no Playground (se
  houver um `ContextMenu`/`DropdownMenu` em `components/ui`, ele).

Administração → Rules: o formulário de regra ganha "Pasta (opcional)" depois
do workspace, e a lista mostra a pasta da regra.

`pages/Api/catalog.ts` documenta os novos endpoints.

## Decisões minhas (o usuário pediu para começar direto)

- Pastas aninhadas, restrição por pasta e regras por pasta, como acima.
- Excluir só pasta vazia (evita perder dashboards sem querer).
- Restringir uma pasta pede `manage`; criar pasta comum pede só escrita.
- Membros de uma regra de pasta veem o workspace (nome) mas só os
  dashboards das pastas a que têm acesso.

## Testes

- Rust: testes de handler com o `fake` Authz para cada linha da tabela de
  API, incluindo: pasta restrita invisível a um viewer do workspace;
  visível a um membro de regra da pasta; subpasta aberta herda da restrita;
  mover objeto troca a relação; excluir pasta não vazia = 409; mover pasta
  para dentro de si = 400; regra de pasta não concede o workspace inteiro.
- Playground: vitest para a árvore (montagem a partir das listas, órfãs no
  primeiro nível) e para o menu de contexto (itens por permissão).
