# API autenticada do Kanban por perfil

A Continuidade 067 expõe o store SQLite v17 a logins vigentes
do próprio perfil. O middleware compara o perfil solicitado à
sessão. A operação revalida a sessão no acesso ao store. A conta
do histórico interno vem da identidade do servidor. A checagem
de prazo é chamada após tomar o lock de escrita e antes de
confirmar a transação. As rotas reutilizam o mesmo tratamento
de identidade, corpo e paginação da API de objetivos.
[Store](profile-kanban-store.md) · [Identidade](identity.md)

| Método e rota | Escopo da resposta |
| --- | --- |
| `GET /api/agents/{profile}/kanban/boards` | Quadros do perfil, ordenados pela chave. `after` é o cursor de chave. |
| `POST /api/agents/{profile}/kanban/boards` | Cria um quadro com `key` e `title`. Retorna `201` e revisão 1. |
| `GET /api/agents/{profile}/kanban/boards/{key}` | Revisão, cartões, dependências e página de eventos do mesmo snapshot. `after` é a última revisão apresentada. |
| `POST /api/agents/{profile}/kanban/boards/{key}/commands` | Aplica `change` ao `card` indicado sob `expected_revision`. Retorna a nova revisão do quadro. |

Uma solicitação para adicionar uma dependência usa a chave do
cartão dependente e a chave do pré-requisito no próprio quadro.

```json
{
  "expected_revision": 4,
  "card": "revisao",
  "change": {"command": "add_dependency", "requires": "levantamento"}
}
```

`create_card` e `rename_card` recebem `title`.
`remove_dependency` recebe `requires`. Os comandos
`start` e `pause` recebem somente o nome do comando.
`complete` e `cancel` exigem `confirmed: true`.
As transições são manuais e alteram o quadro e o histórico.

Na lista de quadros e no histórico, `limit` tem valor padrão 20 e
aceita de 1 a 50. `next_after` avança a página. Os corpos de mutação
aceitam até 8 KiB. Campos desconhecidos e parâmetros duplicados
são recusados. A resposta tem `Cache-Control: no-store`. A API
diferencia sessão ausente ou vencida (`401`), operação sem
permissão de perfil (`403`), chave ausente (`404`), conflito
(`409`) e limite de capacidade (`429`).

Os cartões identificam a coluna e a prontidão. Na projeção de
eventos, as relações usam IDs locais ao quadro. Títulos e contas
ficam fora dos eventos. O snapshot entrega os cartões e arestas
do quadro junto com uma página de eventos. O limite dessa página
se aplica ao histórico.

## Validação

O smoke em loopback exercita requisições concorrentes com a mesma
revisão, recusa de ciclo após reler a revisão, prontidão após
conclusão de pré-requisitos, paginação, capacidade, perfis com a
mesma chave de quadro, fim de sessão e recuperação após reiniciar
o servidor. A regressão da API de objetivos valida a extração
do adaptador compartilhado. O próximo incremento expõe as
operações no Studio.
[Smoke Kanban](../../tests/profile_kanban_api_smoke.py) ·
[Evidência](evidence/profile-kanban-api.json) ·
[Checkpoint](../rades/profile-kanban-api-state.json)
