# Inspeção por nó de uma execução

O operador seleciona um run e um nó. A leitura usa a revisão
publicada que o run fixou e o recorte efetivamente materializado.
Ela usa um snapshot do SQLite e consulta dados existentes da
execução. O runtime não recalcula o nó, nem copia seus dados para
um armazenamento de inspeção.
[ADR 0031](../decisions/0031-workflow-node-inspection.md)

A API proposta é
`GET /api/runs/{run}/steps/{node}/inspection`. Sem parâmetros,
retorna metadados da revisão, estado do step, tentativa, código
de falha, entradas ordenadas e disponibilidade da saída. O modo
`?payload=input&port=express` retorna um checkpoint de entrada.
`?payload=output` retorna o checkpoint do próprio nó. Apenas um
objeto JSON de até 64 KiB é consultado por resposta. A integração
do Studio carrega JSON quando o operador abre uma entrada ou saída.

## Origem e disponibilidade

| Entrada | Proveniência |
|---|---|
| Raiz manual | Objeto registrado na admissão do run, na porta `main`. |
| Conexão comum | Nó e porta de origem da publicação fixada. O conteúdo é o checkpoint validado do predecessor no mesmo run. |
| Junção | Uma entrada por porta, na ordem declarada. Cada porta preserva seu estado e sua origem. |
| Condição ou Switch | A origem conserva a porta binária ou o identificador da rota nomeada. O descarte conserva o ID da decisão. |
| Chamada de subworkflow | A colheita de dados permanece no run selecionado. A saída do nó pai usa o checkpoint dele. |

Uma entrada aparece como `produced`, `pending` ou `skipped`.
`produced` significa que o predecessor gravou um checkpoint
disponível para aquela conexão. A tentativa e o estado do nó
continuam visíveis separadamente. Uma entrada descartada informa
sua decisão e dispensa leitura do checkpoint do predecessor.
Quando a execução é parcial, um nó da publicação fora do recorte
aparece como `outside_projection`, sem entradas nem saída.

A saída distingue `produced` e `unavailable`. O objeto vazio
continua uma saída produzida. Um valor decimal ou inteiro
conserva seu tipo JSON. Falhas expõem apenas o código persistido.
O estado do step distingue execução pendente, concluída,
descartada, cancelada ou terminada em `dead_letter`.

## Autorização e compatibilidade

A leitura exige uma sessão de operador. Publicações protegidas
por MCP usam suas próprias interfaces de aprovação e ficam
fora deste endpoint. Um nó que não pertence à publicação
recebe 404. Um run com detalhes expirados recebe 410. Um pedido
de dados usa uma entrada conhecida ou o seletor de saída. Um
checkpoint indisponível resulta em metadados do estado sem JSON.

Nas versões que materializam entradas, a leitura usa as linhas
persistidas e sua ordem. Nas versões antigas, raiz e ramo
binário usam a aresta fixada, o estado do predecessor e a decisão
persistida de descarte. O plano parcial prevalece mesmo quando a
revisão original usa a representação antiga. A retenção e a leitura
seguem a ordem dos snapshots. Consultas iniciadas após a aplicação
da retenção encontram o registro expirado.

O modelo SQLite cobre entrada da raiz, proveniência de junção,
porta nominal, condição legada, nós fora do recorte, JSON tipado,
leitura de uma porta por vez, erro sanitizado, retenção e autorização.
A validação HTTP e o Studio ficam para os incrementos seguintes.
[Experimento N8-003](../../audit/n8n/continuity-002/README.md#c2-ui--canvas) ·
[Evidência](evidence/workflow-node-inspection-contract.json) ·
[Matriz](../../audit/feature-parity/matrix.csv)
