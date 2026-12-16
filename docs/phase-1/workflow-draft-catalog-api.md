# API do catálogo de rascunhos

`GET /api/workflow-drafts` permite ao operador autenticado listar
rascunhos, inclusive workflows inéditos. Os parâmetros `after` e
`limit` usam o parser de paginação já aplicado nas rotas de
operador. O limite padrão é 20 e o máximo é 50. A resposta retorna
`items` e `next_after`; cursor nulo encerra a paginação.

Cada entrada contém o ID, o nome limitado a 120 caracteres, a
geração, a revisão-base, a revisão pública corrente e o recibo
publicado para essa geração, quando existe. Uma consulta SQLite
parte da chave de rascunho, ordena pelo ID e junta as revisões
pertinentes. O grafo é recuperado separadamente pela rota de
rascunho individual. O catálogo de execução mantém a listagem
de publicações.

O smoke HTTP verifica autorização, nome truncado, validação de
cursores, paginação com inserções entre páginas, ausência de
corpo de nós e coexistência com a API de workflows publicados.
O próximo incremento usa o catálogo na biblioteca do Studio.

[Evidência](evidence/workflow-draft-catalog-api.json) ·
[Checkpoint](../rades/workflow-draft-catalog-api-state.json)
