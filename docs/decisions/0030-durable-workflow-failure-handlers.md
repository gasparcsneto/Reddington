# ADR 0030 · Entrega persistente de falhas a workflows de tratamento

**Estado** · Validada no modelo, no motor Rust com SQLite v32, na API local de operador e no Studio.

Um vínculo de geração explícita fixa duas publicações puras. A
admissão reserva capacidade para eventual tratamento. A transição
terminal grava um registro pendente na mesma transação. Um
supervisor usa esse registro como outbox local, espera sem busy
loop quando a fila está cheia e revalida a geração antes de admitir
um handler. O armazenamento, a fila e a prova de admissão usam a
mesma base SQLite.

Uma chamada síncrona dentro da transição de falha acoplaria o
checkpoint da origem ao tempo do handler. Uma fila efêmera perderia
a intenção em um reinício. O outbox preserva o checkpoint e separa a
admissão do handler da execução dele. A cota de reservas impede
crescimento descontrolado do trabalho pendente.

A chave pela origem limita a uma admissão automática. O handler
herda as garantias normais de lease e retentativa da fila. O evento
usa campos sanitizados e não inicia cascatas. O contrato inicial
exclui efeitos externos.
[Contrato e testes](../phase-1/workflow-failure-handler-contract.md) ·
[Motor e evidência](../phase-1/workflow-failure-handler-engine.md) ·
[API de operador](../phase-1/workflow-failure-handler-api.md) ·
[Studio](../phase-1/studio-workflow-failure-handler.md)
