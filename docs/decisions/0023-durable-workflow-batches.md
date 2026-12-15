# ADR 0023 · Cursor durável para lotes puros

**Estado** · Proposta verificada no modelo SQLite da Continuidade 097.

O IR v6 acrescenta um passo puro que lê uma lista de um checkpoint
confirmado e mantém um cursor por execução e nó. O grafo mantém
as portas e o limite de tamanho do IR v5. O primeiro recorte permite
até 256 itens e até 64 itens por passagem.

Cada passagem confirma um intervalo da lista em transação com
fencing de lease. Ao avançar o cursor, devolve o passo para a
fila quando ainda há itens. A contagem de retentativas é local ao
intervalo corrente. Um cursor confirmado recupera-se por reabertura
e um replay cria um cursor próprio com a mesma publicação e entrada.

A saída é um objeto com os lotes ordenados e a contagem total,
sujeito ao limite de payload existente. O limite protege a
propagação downstream. A ocupação de capacidade continua no nível
do run. O modelo verifica cancelamento, concorrência, rollback e
reabertura antes da integração em Rust.
[Contrato e testes](../phase-1/workflow-batch-contract.md)

A Continuidade 098 integra o cursor ao SQLite v25 e à fila Rust.
O teste HTTP retomou dois intervalos após reiniciar o servidor e
o worker e preservou a publicação original no replay. A API expõe
progresso do passo e limites dos intervalos confirmados.
[Motor e evidência](../phase-1/workflow-batch-engine.md)

A Continuidade 099 integra configuração, eventos e visualização
do cursor no Studio. A validação em Chromium exercita progresso,
cancelamento e replay em desktop e smartphone.
[Studio e aceitação](../phase-1/studio-workflow-batch.md)
