# Junção de ramos no motor Rust

A API autenticada publica o IR v5 e admite manualmente uma revisão
fixada. O nó `join` declara de duas a oito portas de entrada e
produz os valores separados na ordem da publicação. O validador
confere as duas portas de cada aresta, a conectividade e a
ausência de ciclos. Condições e timers seguem compondo o grafo
puro. Agenda e webhook mantêm a admissão IR v1. A edição de
publicações com portas nomeadas fica disponível pela API neste
incremento.
[Contrato e formato](workflow-join-contract.md) ·
[Validador](../../src/model.rs)

A migração SQLite v24 cria uma entrada por porta de destino. A
admissão registra as conexões da revisão e a ordem dessas portas
na mesma transação da fila. O passo muda para `ready` após resolver
todas as entradas com pelo menos uma produzida. O evento
`step.join_ready` confirma a liberação e fica no mesmo commit da
última resolução. Uma junção totalmente ignorada propaga o
descarte sem reivindicação. Seu `skipped_by` reflete a primeira
porta declarada. O envelope se resolve a partir dos checkpoints
confirmados sob o lease do passo. Ultrapassar 64 KiB encerra o
passo com `invalid_output`, usando a dead letter queue existente.
[Persistência por entrada](../../src/workflow_join.rs) ·
[Fila e execução](../../src/sqlite.rs)

O teste HTTP publicou IR v5, armou uma espera antes da junção e
encerrou o worker e o servidor. A reabertura preservou a espera e
o passo pendente. Dois workers retomaram o processamento e o
histórico confirmou um único evento de liberação e uma
reivindicação para a junção. O replay usou a ordem e a duração da
publicação original mesmo após a criação de uma revisão diferente.
[Teste de processo](../../tests/workflow_join_smoke.py)

Os testes Rust também verificam portas inválidas, ramos ignorados,
objetos vazios, espera depois da junção, corrida entre workers,
rollback, lease vencido, cancelamento, falha terminal e tamanho
de saída. A migração exercita um banco v23 com um timer IR v4
armado e preserva o registro do run e de seus eventos. As regressões
dos contratos anteriores foram executadas em conjunto.
[Testes Rust](../../tests/durable/workflow_join.rs) ·
[Evidência](evidence/workflow-join-engine.json)

A próxima etapa é configurar e inspecionar as portas da junção no
Studio. A observação upstream de N8-016 mantém o escopo estático
da auditoria.
