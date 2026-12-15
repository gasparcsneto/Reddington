# Contrato de junção determinística para workflows puros

O IR v5 proposto acrescenta o nó `join` e a porta de destino
`to_port` às arestas. O nó espera a resolução de todas as entradas
declaradas. Se pelo menos uma delas recebeu um objeto, a conclusão
confirmada entrega pela porta `main` um objeto com a situação de
cada entrada. O primeiro recorte cobre admissão manual de uma
publicação fixa e composição com nós puros, condições e esperas UTC.
[ADR 0022](../decisions/0022-pure-workflow-join.md) ·
[Contrato de condições](workflow-conditions-contract.md) ·
[Contrato de esperas](workflow-wait-contract.md)

## Publicação

Cada `join` declara de duas a oito portas distintas em `inputs`.
Um nome usa de 1 a 64 caracteres ASCII alfanuméricos, hífen ou
sublinhado. Cada aresta do IR v5 identifica as duas extremidades
(`from`, `from_port`, `to`, `to_port`). O gatilho manual não recebe
arestas. Os demais nós que não sejam `join` recebem uma aresta na
porta `main`. Cada porta de destino recebe exatamente uma aresta.
As saídas da condição continuam `true` e `false`. Todos os outros
nós puros emitem pela porta `main`.

O grafo continua limitado a 100 nós e 99 arestas. A publicação
valida tipos, portas, cardinalidade, raiz manual única, ausência de
ciclos e alcance a partir da raiz. Um predecessor pode alimentar
mais de uma entrada por arestas explícitas. O grafo admite mais de
um predecessor somente quando o nó declara portas de junção. As
publicações IR v1 a v4 mantêm seus formatos, semântica e checkpoints.
Agenda e webhook conservam a qualificação atual para IR v1.
[Validador atual](../../src/model.rs)

```json
{
  "schema_version": 5,
  "id": "depois-do-prazo",
  "name": "Juntar com o prazo",
  "nodes": [
    {"id": "inicio", "kind": "manual"},
    {"id": "imediato", "kind": "set", "fields": {"rota": "imediata"}},
    {"id": "prazo", "kind": "wait", "wait_ms": 1000},
    {"id": "juntar", "kind": "join", "inputs": ["instantaneo", "temporizado"]}
  ],
  "edges": [
    {"from": "inicio", "from_port": "main", "to": "imediato", "to_port": "main"},
    {"from": "inicio", "from_port": "main", "to": "prazo", "to_port": "main"},
    {"from": "imediato", "from_port": "main", "to": "juntar", "to_port": "instantaneo"},
    {"from": "prazo", "from_port": "main", "to": "juntar", "to_port": "temporizado"}
  ]
}
```

## Resolução das entradas

Cada entrada tem identidade durável `(run, node, port)` e começa
em `pending`. Quando o passo de origem confirma a saída pela porta
ligada, a entrada muda para `produced`. Quando a condição escolhe
outra saída ou quando o passo de origem é ignorado, a entrada muda
para `skipped` e registra a decisão que causou o descarte.
O prazo de uma espera em `sleeping` mantém pendente a entrada
dependente até que sua saída seja confirmada.

A chegada de uma entrada atualiza apenas as conexões dependentes
daquela saída. Se todas as entradas estiverem resolvidas e existir
pelo menos uma produzida, o passo muda uma vez de `waiting` para
`ready` e registra `step.join_ready`. A fila pode reivindicar o passo
no ciclo normal. Se todas as entradas forem ignoradas, o passo
também é ignorado, com zero tentativas. Para a projeção única
`skipped_by`, a junção usa a decisão da primeira porta na ordem
publicada. O descarte propaga-se às entradas descendentes sem
atingir uma junção que ainda aguarda outros predecessores.

A confirmação da origem, o fechamento das entradas afetadas e o
agendamento ou descarte dos passos dependentes ocorrem em conjunto.
Dois workers podem terminar predecessores em paralelo. A escrita
serializada decide uma única passagem do passo para `ready`. A
transação que confirma a última entrada também registra o evento.
Se uma escrita falhar, a operação inteira pode ser refeita usando
o fencing e o orçamento de tentativas existentes.
[Fila e checkpoints](../decisions/0004-runtime-contracts.md)

## Saída, erro e recuperação

A saída é `{"inputs":[...]}`, na ordem da lista `inputs` da
publicação. Cada elemento contém `port` e `state`. Uma entrada
`produced` inclui `value` com o objeto do checkpoint confirmado.
Uma entrada `skipped` omite `value`. Um objeto vazio continua
sendo um valor produzido. Campos de objetos distintos permanecem
dentro de seus próprios valores. A conclusão não varia com a ordem
das arestas no JSON ou com a chegada dos workers.

```json
{
  "inputs": [
    {"port": "primaria", "state": "produced", "value": {}},
    {"port": "alternativa", "state": "skipped"}
  ]
}
```

A saída inteira respeita o limite existente de 64 KiB. O excesso
gera falha terminal do passo e o run vai para a dead letter queue
sem propagar uma saída parcial. Uma falha terminal em outro
ramo ou o cancelamento do run impede novas liberações e preserva
os checkpoints confirmados. Uma falha transitória ou lease vencido
da origem conserva a entrada pendente até nova tentativa ou
encerramento. Uma junção já apta recompõe seus valores a partir dos
mesmos checkpoints em caso de retry. Os eventos operacionais da
junção incluem identificadores e estados, enquanto os valores dos
predecessores ficam nas saídas privadas.

A consulta do resultado usa as folhas do grafo ativo. Uma condição
cuja porta selecionada está desconectada pode fornecer uma folha.
Um nó sem entrada produzida e que foi ignorado não fornece saída.
O replay cria uma execução com a publicação e o input originais e
reconstrói as entradas. As esperas dessa execução calculam novos
prazos com os valores da publicação fixada.

## Verificação e escopo

O modelo usa o mesmo esquema de referência dos contratos anteriores
e acrescenta a relação por porta. Os testes cobrem validação de grafo,
ordem de saída, condições, propagação de descartes, concorrência de
conexões, rollback, fencing, falha terminal, limites, cancelamento,
esperas em ambos os lados da junção, reabertura e replay. O banco
também hospeda execuções dos modelos de condição e espera anteriores.
A qualificação do motor Rust deve testar a migração do esquema
atual, compatibilidade IR v1 a v4, HTTP e reinício de workers.

N8-016 registra estaticamente um nó de junção no n8n 3.5.6, SHA
`e0804bab8702a0a0313b632e4180f3a3cfff4226`. A auditoria dessa
referência não contém observação de runtime para a junção. A
semântica de rendezvous por portas declaradas é a proposta
independente do Reddington. Modos tabulares de combinação ficam
fora deste recorte.
[Matriz N8-016](../../audit/feature-parity/matrix.csv) ·
[Modelo executável](../../tests/test_workflow_join_contract.py) ·
[Evidência](evidence/workflow-join-contract.json)
