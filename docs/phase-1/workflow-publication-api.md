# API de rascunhos de workflow

As rotas exigem sessão de operador autenticada. O middleware existente
verifica origem local e responde com `Cache-Control: no-store`.

| Método e caminho | Efeito |
| --- | --- |
| `GET /api/workflows/{id}/draft` | Lê a geração, a base, o documento salvo e o último ator do rascunho |
| `PUT /api/workflows/{id}/draft` | Salva o documento quando a geração esperada e a revisão-base ainda correspondem ao estado |
| `POST /api/workflows/{id}/draft/publish` | Publica a geração revisada ou devolve a revisão já associada a ela |

A gravação recebe `workflow`, `expected_generation` e
`base_revision`. O primeiro save usa geração esperada nula. Para
workflow ainda não publicado, a revisão-base também é nula. A ação
de publicação recebe `generation` e `expected_revision`.
O servidor verifica o ID da rota, os limites do corpo, a validade
da revisão e as precondições do armazenamento. Uma edição ou
publicação concorrente retorna 409 enquanto o documento aberto
pode ser recuperado para revisão explícita.

Os rascunhos ficam fora do catálogo executável. A publicação
autenticada do rascunho está disponível para workflows manuais
válidos. Workflows protegidos por MCP continuam sujeitos ao fluxo
especial de publicação direta. A ação de rascunho preserva o
limite de corpo existente e o mesmo caminho de publicação SQLite.

O smoke HTTP cobre autorização, run recusado antes da publicação,
rascunho incompleto, conflitos da API direta, recuperação de um
recibo após reinício, publicação protegida e sessão revogada.

[Evidência](evidence/workflow-publication-api.json) ·
[Checkpoint](../rades/workflow-publication-api-state.json)
