# ADR 0022 · Junção durável por portas de destino

**Estado** · Proposta verificada no modelo SQLite da Continuidade 094.

O IR v5 introduz o nó puro `join` e torna explícitas as duas portas
de cada aresta. O IR anterior continua a representar um predecessor
único. O primeiro recorte conserva os limites de tamanho do grafo e
admite junções de duas a oito portas em execuções manuais.

O store associa uma entrada durável à publicação e a cada identidade
de execução, passo e porta. Uma condição resolve suas portas
descartadas e uma espera mantém sua saída pendente até o vencimento
confirmado. Uma junção espera todas as entradas. Se pelo menos uma
produziu um objeto, emite um envelope com valores separados e
ordenados pela lista de portas declarada no workflow. Se todas foram
ignoradas, registra o descarte com zero tentativas.

Os checkpoints dos predecessores continuam sendo a fonte dos
objetos. A fila existente gerencia reivindicação, retries e
capacidade. A mesma transação fecha as entradas afetadas e
registra a liberação. O encerramento por falha ou cancelamento
bloqueia novas liberações. O replay recria o grafo da revisão
original com as próprias identidades de entrada.

O modelo SQLite verificou cardinalidade, ordenação, disparo único
com concorrência, propagação, fencing, rollback, reabertura e
replay. A migração do banco Rust e a integração HTTP seguem como
critérios do próximo incremento.
[Contrato e evidência](../phase-1/workflow-join-contract.md)

A Continuidade 095 integra o IR v5 ao SQLite v24 e à fila Rust.
A qualificação inclui migração de uma base com timer IR v4,
concorrência entre conexões e reabertura do servidor e do worker
por HTTP. O Studio orienta o operador a editar publicações com
portas nomeadas pela API até a etapa de edição visual.
[Motor e evidência](../phase-1/workflow-join-engine.md)

A Continuidade 096 oferece portas nomeadas no Studio e valida a
edição, a ordem dos resultados, o histórico e o replay em desktop
e smartphone.
[Studio e aceitação](../phase-1/studio-workflow-join.md)
