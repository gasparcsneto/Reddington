# API autenticada de objetivos

A Continuidade 063 oferece operações de objetivos a logins vigentes
do próprio perfil. O middleware resolve o perfil a partir do caminho.
A aplicação revalida a sessão ao acessar o SQLite e deriva a
referência privada à conta do servidor. Membros do mesmo perfil
podem retomar objetivos em outra sessão. O operador, o modo legado
e outros perfis ficam fora desse escopo.

| Método e rota | Resultado |
| --- | --- |
| `GET /api/agents/{profile}/goals` | Lista resumida em ordem de chave. Recebe `after` e `limit`. |
| `POST /api/agents/{profile}/goals` | Cria um objetivo em rascunho. Recebe `key` e `definition` com `title` e `criteria`. Retorna `201`. |
| `GET /api/agents/{profile}/goals/{key}` | Retorna definição, estado, revisão e horários. |
| `POST /api/agents/{profile}/goals/{key}/commands` | Aplica `change` sob `expected_revision` e retorna a nova revisão. |
| `GET /api/agents/{profile}/goals/{key}/events` | Retorna o objetivo e os eventos do mesmo snapshot. Recebe `after` como revisão e `limit`. |

Exemplo de criação e confirmação de conclusão, respectivamente.

```json
{"key":"contas","definition":{"title":"Revisar contas","criteria":"Conferir os três totais"}}
```

```json
{"expected_revision":4,"change":{"command":"complete","confirmed":true}}
```

O corpo das mutações é limitado a 16 KiB. A página padrão tem
20 itens, com limite de 50. As respostas têm `Cache-Control: no-store`.
Paginação usa `next_after` e aceita os identificadores ASCII do
contrato. São recusados campos e parâmetros desconhecidos ou
duplicados. O servidor diferencia falta de sessão (`401`), falta de
permissão (`403`), ausência no perfil (`404`) e conflito (`409`).
Os eventos expõem apenas revisão, comando, estado e horário.

A identidade permanece válida durante a escrita. Se o prazo de
login expirar antes do commit, o store reverte estado e evento.
A nova sessão de um membro pode consultar o estado confirmado,
inclusive após reiniciar o servidor. Ativar o objetivo altera
somente o registro e a auditoria.

## Validação

O smoke em loopback exercita a matriz de escopo, corpo e páginas
limitados, conflito de revisão, confirmação de conclusão,
substituição de login, logout e reabertura do banco HTTP. O
teste Rust injeta expiração antes do commit e verifica rollback.
O próximo incremento usa estas rotas no Studio.
[Contrato](profile-goals-contract.md) ·
[Smoke HTTP](../../tests/profile_goals_api_smoke.py) ·
[Evidência](evidence/profile-goals-api.json)
