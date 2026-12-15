# Contrato de processamento em lotes para workflows puros

O IR v6 proposto acrescenta o nó `batch`. Ele lê uma lista de um
checkpoint confirmado, divide seus itens em trechos consecutivos
e confirma cada trecho junto de um cursor durável. Após o último
trecho, emite um objeto com a lista ordenada de lotes e a contagem
total de itens. O primeiro recorte admite publicação fixa, execução
manual e processamento puro dentro de um passo de um grafo
acíclico.
[ADR 0023](../decisions/0023-durable-workflow-batches.md) ·
[Contratos do IR v5](workflow-join-contract.md)

## Publicação e limites

O nó declara `item_path`, uma lista de uma a dezesseis chaves de
objeto de até 64 bytes UTF-8 cada, e `batch_size`, um inteiro de
1 a 64. A entrada apontada pode conter até 256 itens de qualquer
tipo JSON. A validação de execução rejeita um caminho ausente, um
valor que não seja lista ou um total acima do limite. Uma lista
vazia conclui com zero itens e zero lotes. A entrada continua sob
o limite de 64 KiB aplicável aos checkpoints de objetos JSON.

O passo recebe e emite pela porta `main`. As arestas mantêm as
portas explícitas do IR v5. Condições, esperas e junções conservam
seus formatos e semântica. Os limites de 100 nós, 99 arestas e 128
runs abertos também valem no IR v6. Publicações e execuções de IR
v1 a v5 mantêm os contratos anteriores. Agenda e webhook continuam
qualificados para IR v1.
[Validador atual](../../src/model.rs) · [Estado da fila](../../src/sqlite.rs)

```json
{
  "schema_version": 6,
  "id": "agrupar",
  "name": "Dividir itens em lotes",
  "nodes": [
    {"id": "inicio", "kind": "manual"},
    {"id": "lotes", "kind": "batch", "item_path": ["items"], "batch_size": 5}
  ],
  "edges": [
    {"from": "inicio", "from_port": "main", "to": "lotes", "to_port": "main"}
  ]
}
```

Com `{"items":[0,1,2,3,4,5,6,7,8,9,10]}` na entrada, o resultado
do passo `lotes` é `{"batches":[[0,1,2,3,4],[5,6,7,8,9],[10]],"item_count":11}`.
A divisão preserva a ordem e o tipo de cada item, inclusive
objetos, listas aninhadas, nulo e números.

## Cursor, lease e fila

Cada execução mantém um cursor de base zero por passo. O primeiro
lease válido determina o total a partir do checkpoint do predecessor
fixado e começa em zero. Uma passagem processa apenas o intervalo
semiaberto `[cursor, min(cursor + batch_size, total))`. A identidade
durável do intervalo reúne a execução, o nó e o índice inicial.

A gravação do intervalo, o avanço do cursor e o evento
`step.batch_checkpoint` compartilham uma transação sob o lease
válido. O evento registra os limites do intervalo, enquanto os
itens ficam nos checkpoints privados. Havendo mais trabalho, o
passo volta para `ready`, libera o worker e preserva a época de
lease para fencing. Ele consome uma única vaga de run aberto e
retoma pelo caminho normal da fila. Nenhuma fila paralela por item
é criada. O próximo dispatch pode usar outro worker.

O orçamento de tentativas aplica-se ao intervalo atual. Uma falha
transitória ou um lease vencido conserva o cursor e segue a
política normal de retentativa. Uma confirmação bem-sucedida
reinicia a contagem de tentativas para o próximo intervalo. A
ordem da fila continua a mesma do runtime, com a duração de cada
passagem limitada a um lote.
[Política de recuperação da fila](../decisions/0004-runtime-contracts.md)

## Conclusão e recuperação

O último commit reúne os lotes em ordem, valida o objeto de saída
contra o limite de 64 KiB e confirma o passo para liberar os
dependentes. Apenas o objeto final aparece como saída do nó. Se
o envelope ultrapassar o limite, o run vai para dead letter sem
liberar uma saída parcial. Os intervalos já confirmados permanecem
disponíveis como checkpoints privados.

Rollback reverte o avanço do cursor, o intervalo e seu evento em
conjunto. Reabrir o SQLite preserva o último cursor confirmado.
Um worker com lease vencido não pode gravar um intervalo nem
avançar o cursor. Cancelamento ou falha terminal em outro ramo
impede novas confirmações e conserva os registros anteriores. O
replay fixa a publicação e entrada da execução original e cria
um cursor novo em zero.

## Verificação e escopo

O modelo SQLite cobre 11 itens em lotes de cinco, a entrada vazia,
os limites de itens e de payload, tipos JSON, duas conexões
concorrentes, fencing, rollback, cancelamento, capacidade
compartilhada, reabertura e replay. Ele preserva a execução das
publicações de junção no mesmo banco. A migração para Rust e a
aceitação HTTP com worker reiniciado ficam para o incremento
seguinte.
[Modelo executável](../../tests/test_workflow_batch_contract.py) ·
[Evidência](evidence/workflow-batch-contract.json)

A Continuidade 002 testou no n8n 3.5.6, SHA
`e0804bab8702a0a0313b632e4180f3a3cfff4226`, um loop unitário de
três itens com quatro invocações, incluindo a finalização. A
divisão em tamanhos 5, 5 e 1 foi testada no modelo independente
do Reddington. A qualificação cobre a divisão pura dentro de um
passo. Ciclos no canvas, efeitos externos por item e subworkflows
por lote dependem de contratos separados.
[Auditoria experimental](../../audit/n8n/continuity-002/README.md) ·
[Matriz N8-014](../../audit/feature-parity/matrix.csv)
