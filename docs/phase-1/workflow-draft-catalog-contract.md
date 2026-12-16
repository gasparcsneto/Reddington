# Catálogo de rascunhos de workflow

O operador autenticado pode descobrir rascunhos salvos sem conhecer o ID.
O catálogo é separado de **Saved workflows**, cujo conteúdo continua
restrito a revisões publicadas e executáveis.

## Página proposta

`GET /api/workflow-drafts?after=<id>&limit=<n>` lista metadados em ordem
binária crescente do ID. A página padrão usa 20 entradas e o máximo é 50.
`after` é opcional e aceita o formato já usado para IDs de workflow. A
consulta busca uma entrada além do limite para determinar se retorna
`next_after`. Quando não há página seguinte, `next_after` é nulo.

Cada entrada contém ID, nome com até 120 caracteres Unicode, geração
corrente de rascunho, revisão-base, última revisão pública e a revisão
associada ao recibo dessa geração, se houver. A consulta omite o corpo
do grafo, atores e entradas ou saídas de runs. Strings são apresentadas
como texto no navegador. O papel de operador concede o mesmo escopo já
exigido para ler um rascunho individual e é revalidado a cada página.

A revisão pública e o recibo da geração informam estados distintos.
Uma revisão direta posterior pode atualizar a última publicação sem
alterar a revisão do recibo. A lista pode conter um rascunho sem base
ou sem publicação. A abertura de uma entrada consulta a geração vigente
pelo endpoint individual e mostra a geração efetivamente carregada.
Qualquer gravação continua condicionada à geração e base exibidas.

A leitura usa a chave primária de rascunho e os índices de publicação.
Cada página reflete um snapshot SQLite. Uma inserção anterior ao cursor
aparece quando o operador atualiza a lista desde a primeira página.
Inserções posteriores ao cursor podem aparecer na mesma navegação.
Atualizações de conteúdo não alteram a posição do ID.

O modelo de referência cobre autorização simulada, projeção de metadados,
limites, cursor com inserções concorrentes entre páginas e separação entre
recibo e publicação corrente. A autenticação do servidor, o plano SQL e a
abertura no Studio serão qualificados nos respectivos incrementos.

[Evidência](evidence/workflow-draft-catalog-contract.json) ·
[Checkpoint](../rades/workflow-draft-catalog-contract-state.json)
