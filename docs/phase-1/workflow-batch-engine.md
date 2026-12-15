# Lotes com cursor durável no motor Rust

A API autenticada publica o IR v6 e admite manualmente a revisão
fixada. O nó `batch` lê uma lista de até 256 itens pelo caminho
`item_path`, confirma intervalos de até 64 itens e emite o objeto
final com `batches` e `item_count`. Ele compõe o grafo puro com
condições, junções e esperas. O Studio orienta a edição dessas
publicações pela API neste incremento.
[Formato e semântica](workflow-batch-contract.md) ·
[Validação](../../src/model.rs)

A migração SQLite v25 acrescenta o cursor e os intervalos por
identidade de execução e nó. O motor calcula o trecho a partir do
checkpoint confirmado, valida o lease e atualiza o cursor e o
evento em uma transação. Cada confirmação com trabalho pendente
recoloca o passo em `ready` e reinicia seu orçamento de tentativas
para o intervalo seguinte. O run conserva sua vaga na fila
enquanto o worker pode assumir outro passo. O snapshot do run
mostra `batch.cursor`, `batch.total` e `batch.state` após a
inicialização. O feed informa os limites inclusivo e exclusivo
por `batch_first` e `batch_next` no evento `step.batch_checkpoint`.
[Persistência e fencing](../../src/workflow_batch.rs) ·
[Contrato da fila](../../src/sqlite.rs)

O último commit valida a saída inteira contra o limite de 64 KiB
antes de liberar os filhos. Uma entrada inválida ou um objeto
final acima do limite termina em `invalid_output`. O
cancelamento e a falha terminal encerram cursores ativos e
preservam os intervalos confirmados. O replay restaura a
publicação e a entrada originais e cria outro cursor.
[Testes de durabilidade](../../tests/durable/workflow_batch.rs)

No teste HTTP, uma falha injetada na fixture SQLite bloqueou a
reivindicação seguinte depois do primeiro lote. O servidor e o
worker foram encerrados. A reabertura preservou o cursor em 5.
Após retirar a injeção, o worker concluiu os intervalos 5–10 e
10–11 e emitiu a saída uma vez. Uma segunda publicação mudou o
tamanho do lote, e o replay manteve a revisão original e os três
intervalos. Os casos Rust também cobrem rollback, lease expirado,
retentativas, migração de um banco v24 com execução IR v5, pressão
na fila, valores vazios e tipos numéricos.
[Teste HTTP](../../tests/workflow_batch_smoke.py) ·
[Evidência](evidence/workflow-batch-engine.json)

O próximo incremento integra a configuração e o progresso no
Studio. A evidência upstream de N8-014 permanece a observação
da Continuidade 002.
