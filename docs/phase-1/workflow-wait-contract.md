# Contrato de espera temporizada para workflows puros

O IR v4 proposto acrescenta o nó `wait` ao grafo puro do IR v3. O nó
recebe um objeto JSON, aguarda até o prazo gravado e entrega o mesmo
objeto pela porta `main`. A configuração `wait_ms` é um inteiro de
1 a 86.400.000 milissegundos. O primeiro recorte cobre duração relativa
em UTC e admissão manual de uma publicação fixa. A árvore, seus limites
e as portas `true` e `false` das condições seguem o IR v3. A espera tem
uma entrada `main`, um predecessor e zero ou mais filhos.
[Contrato de condições](workflow-conditions-contract.md) ·
[ADR 0021](../decisions/0021-durable-timed-waits.md)

```json
{
  "schema_version": 4,
  "id": "intervalo-local",
  "name": "Intervalo local",
  "nodes": [
    {"id":"inicio","kind":"manual"},
    {"id":"aguardar","kind":"wait","wait_ms":1000},
    {"id":"resultado","kind":"set","fields":{"pronto":true}}
  ],
  "edges": [
    {"from":"inicio","from_port":"main","to":"aguardar"},
    {"from":"aguardar","from_port":"main","to":"resultado"}
  ]
}
```

Webhooks, callbacks, formulários e retomar manualmente uma espera são
casos de outros contratos. Agenda e webhook local conservam a
qualificação existente para IR v1. Runs já admitidos em IR v1, IR v2
e IR v3 continuam a usar sua publicação e o formato registrado.

## Prazo e estado da fila

A condição anterior ou o predecessor libera o nó para reivindicação
normal. Com o lease válido, uma transação arma a espera. A origem do
prazo é o relógio UTC confiável amostrado na operação de armar, depois
de adquirir a escrita. A transação guarda `armed_ms`, calcula `wake_ms`
pela soma verificada da duração e persiste o identificador da execução,
o nó e a época do lease que armou o prazo. A faixa de UTC aceita para
essa operação vai de `0` a `253402300799999` ms. Uma soma fora da faixa
falha sem criar um timer parcial. Uma falha transitória anterior ao
commit segue o orçamento e o fencing dos leases existentes.

A mesma transação muda o passo de `leased` para `sleeping`, libera o
worker e o prazo do lease, mantém a época de armamento e emite
`step.wait_armed`. A execução permanece `running` e conta para o limite
compartilhado de 128 runs abertos. O passo em espera não usa uma vaga
de worker e não é elegível para `claim` ou para a coleta de leases
expirados. A tentativa de armamento continua visível. A conclusão do
prazo não acrescenta uma tentativa.

```mermaid
stateDiagram-v2
    ready --> leased: claim
    leased --> ready: lease expirado ou retry
    leased --> sleeping: prazo confirmado
    sleeping --> succeeded: vencimento confirmado
    sleeping --> cancelled: cancelamento ou falha do run
```

O tempo de elegibilidade é UTC absoluto, persistido no SQLite. Uma
reabertura usa o mesmo valor de `wake_ms`. Um ajuste do relógio para
trás adia a elegibilidade. Um ajuste para frente pode fazer o prazo
se tornar elegível antes da duração correspondente em um relógio
monotônico. Se o runtime estiver indisponível após o vencimento, a
uma passagem posterior o retoma quando houver um worker em funcionamento.
O intervalo configurado é um piso de elegibilidade em UTC, sem
promessa de latência exata de retomada.

## Retomada serializada

Antes de buscar passos prontos, o worker verifica se há prazos
vencidos. O índice dos registros pendentes ordena por `wake_ms`, ID de
execução e ID de nó. Cada transação processa até 32 registros e relê o
estado do run, do timer e do passo. Um timer só pode concluir quando
`now_ms >= wake_ms`, o run está `running`, o passo está `sleeping` e a
época ainda coincide com o armamento. O registro mantém identidade
única por execução e nó.

A conclusão é interna à fila e dispensa uma nova reivindicação do nó
de espera. A transação muda o timer de pendente para retomado, grava a
saída a partir do checkpoint confirmado do predecessor, conclui o
passo, emite `step.wait_elapsed` e `step.succeeded`, e libera os filhos.
Um `wait` que seja folha fornece a saída do caminho ativo. A conclusão
do último passo ativo confirma o run. Se qualquer escrita falhar, as
conclusões daquele lote são revertidas e podem ser reavaliadas.

A escolha do ramo permanece no checkpoint que a produziu. Um `wait`
em ramo ignorado conserva `skipped`, zero tentativas e nenhum timer.
As consultas podem mostrar `wake_ms` do passo e do evento, além do
estado do timer. Os eventos registram identificadores e prazo. A
entrada permanece no checkpoint privado do predecessor.

## Cancelamento e replay

Cancelamento de um run aberto encerra seus timers pendentes na mesma
transação. Se cancelar for o primeiro commit, o prazo não libera os
filhos. Se a retomada confirmar antes, a saída já concluída permanece
e o cancelamento alcança os passos ainda pendentes. Se a retomada
concluir todo o run, o cancelamento recebe o conflito terminal
existente. A falha terminal de um ramo paralelo cancela as outras
esperas pendentes. Repetir o cancelamento de um run já cancelado
preserva o resultado e o evento anteriores.

O replay de um run terminal cria outra execução com a publicação e a
entrada originais. Quando seu nó arma uma espera, calcula um prazo
novo usando a duração fixada naquela publicação. O replay conserva o
registro e os resultados da execução de origem. O contrato garante
uma única transição de retomada por identidade durável no mesmo banco.
Um snapshot antigo pode representar um momento anterior a esse commit.
[Fila e recuperação](../decisions/0004-runtime-contracts.md) ·
[Implementação atual da fila](../../src/sqlite.rs)

## Evidência e limites

A referência N8-019 registra estaticamente modos de espera por tempo,
webhook e formulário no n8n 3.5.6, SHA
`e0804bab8702a0a0313b632e4180f3a3cfff4226`. A implementação de referência
do Reddington é independente e foi exercitada apenas para duração
relativa. A auditoria upstream não registrou uma execução observada
para N8-019.

O modelo usa um banco SQLite temporário, relógio injetado, conexões
independentes e transações reais. Ele exercita rollback no armamento e
na retomada, fronteiras de UTC, concorrência, cancelamento, recuperação,
replay, fila compartilhada e compatibilidade com decisões anteriores.
A integração em Rust, os sinais de estado da API e a medição real de
latência após reinício são critérios do próximo incremento.
[Matriz N8-019](../../audit/feature-parity/matrix.csv) ·
[Modelo executável](../../tests/test_workflow_wait_contract.py) ·
[Evidência](evidence/workflow-wait-contract.json)
