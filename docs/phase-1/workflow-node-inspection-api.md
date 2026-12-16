# API local de inspeção por nó

`GET /api/runs/{run}/steps/{node}/inspection` exige uma sessão
de operador. A consulta padrão mostra a identidade do step e a
proveniência das entradas. Uma consulta pode incluir um checkpoint.

| Seleção | Resposta |
|---|---|
| Sem query | Revisão, estado, tentativa, código de falha quando disponível e disponibilidade das entradas e saída. |
| `?payload=input&port=main` | Metadados e, se produzida, a entrada da porta indicada. |
| `?payload=output` | Metadados e o checkpoint da saída quando produzido. |

Cada resposta consulta no máximo um objeto JSON de checkpoint.
O limite é de 64 KiB para os dados do checkpoint. O servidor
verifica o tamanho do registro antes de decodificá-lo. A consulta
de metadados mantém o campo `checkpoint` ausente. Uma junção
informa as portas na ordem declarada, inclusive as descartadas ou
pendentes.

A consulta roda dentro de um snapshot SQLite e usa a revisão
registrada no run. As entradas materializadas preservam as portas
nominais e binárias. A inspeção de um nó de chamada lê somente
o run selecionado. Para consultar o nó do subworkflow, use o ID
do run filho. O plano parcial distingue um step descartado de um
nó da publicação que ficou fora do recorte.

O HTTP retorna 403 para publicações de MCP protegido, 404 para
nós desconhecidos e 410 para runs com detalhes expirados.
Recebe 400 quando a seleção de payload é ambígua. As respostas
usam `Cache-Control: no-store`.
[Contrato e semântica](workflow-node-inspection-contract.md) ·
[Evidência](evidence/workflow-node-inspection-api.json)
