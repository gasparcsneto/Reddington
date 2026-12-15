# Espera temporizada no motor Rust

A API autenticada publica o IR v4 e admite manualmente uma revisão
fixada. O nó `wait` aceita de 1 a 86.400.000 ms e entrega o checkpoint
do predecessor pela porta `main`. O IR v4 também aceita as condições
e portas do IR v3. O editor atual encaminha a edição de workflows
temporizados para a API. Agendas e webhooks conservam a admissão IR v1.
[Contrato IR v4](workflow-wait-contract.md) ·
[ADR 0021](../decisions/0021-durable-timed-waits.md)

O SQLite v23 guarda o prazo UTC e a época do lease. A origem do prazo é
amostrada depois de adquirir a transação de escrita e passa pelo fencing
do lease. A espera libera o worker e conta para o limite de 128 runs
abertos. Cada passagem pode retomar até 32 timers vencidos antes de
buscar novos passos. O mesmo commit confirma a saída, registra o evento
e libera os filhos. Nenhum worker reivindica o nó pela segunda vez
para concluir a espera. Cancelamento e falha terminal cancelam timers
pendentes. O replay recalcula o prazo para a execução criada e usa a
duração da publicação original.
[Persistência e processamento](../../src/workflow_wait.rs)

A consulta de execução expõe `wake_ms` e `timer_state` quando o passo
possui um timer. O feed registra `step.wait_armed` e `step.wait_elapsed`
com o prazo UTC. O evento de vencimento é emitido pela fila e não tem
identidade de worker. As respostas de passos e eventos anteriores
continuam omitindo os campos da espera.
[API e fila](../../src/sqlite.rs)

O teste HTTP publica e admite um workflow de 1.500 ms. Ele encerra o
worker após armar a espera, fecha o servidor, reabre o banco após o
prazo e verifica que outro processo conclui a execução uma vez. O
caso também exercita replay e cancelamento. Uma amostra local do build
debug registrou 46 ms do início da reinicialização do worker até a
confirmação por HTTP. Esse valor inclui inicialização e polling do
teste e é uma observação de recuperação.
[Teste de processo](../../tests/workflow_wait_smoke.py) ·
[Concorrência, rollback e migração em Rust](../../tests/durable/workflow_wait.rs) ·
[Evidência](evidence/workflow-wait-engine.json)

A qualificação cobre esperas relativas com entrada manual. O próximo
incremento adiciona edição e inspeção da espera pelo Studio.
