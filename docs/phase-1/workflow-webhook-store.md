# Store Rust de webhook local

O SQLite v21 acrescenta registros de webhook, recibos e trilha de
admissão. A migração preserva workflows, execuções, agendas e seus
históricos. Um operador cria um registro pausado para uma publicação
pura imutável. O store verifica a autoridade nas operações de gestão
e permite ao chamador revalidar a sessão antes do commit.

O store aceita uma credencial base64url canônica de 32 bytes e guarda
somente o verificador. A futura entrada HTTP será responsável por
emitir a credencial a partir da fonte de entropia do sistema. A
metainformação administrativa indica se há credencial configurada.
Habilitação, rotação e revogação exigem a geração esperada. A operação
de rotação conserva os recibos. A de revogação remove o verificador e
mantém o trabalho confirmado anteriormente.
[Contrato v1](workflow-webhook-contract.md) ·
[Store](../../src/workflow_webhook.rs)

## Admissão e recuperação

A autorização inicial produz um vínculo transitório entre o registro,
a geração e a credencial. O parser limita o evento, exige objeto JSON
UTF-8 com nomes únicos e valida valores e profundidade. Ele rejeita a
credencial apresentada quando aparece em nomes ou valores. O cálculo
do digest distingue corpos com bytes diferentes, inclusive quando
resultam nos mesmos valores JSON.

A transação revalida a credencial e a geração. A consulta de recibo
ocorre antes da capacidade da fila. Uma admissão nova reutiliza a
criação de execução, passos e evento da fila normal. A gravação do
recibo e do evento de auditoria faz parte da mesma transação. O
recibo conserva o ID da execução após reabrir o banco. A trilha
registra ação, geração, operador quando aplicável e hora. O evento
validado permanece na entrada privada do run.

O backup gerenciado pausa os registros com credenciais, remove seus
verificadores na cópia e conserva execuções e recibos. A cópia exige
rotação e nova habilitação para aceitar eventos. A fonte conserva sua
configuração. Esta regra se aplica ao backup gerenciado. A restauração
de uma cópia antiga pode ter perdido recibos que já existiam no estado
posterior.

## Aceitação

Oito testes Rust exercitam migração da v20, autorização, bloqueio de
publicações IR v2, execução no worker puro com revisão fixada, escopo
das credenciais, rotação, revogação, capacidade compartilhada,
validação de entrada, disputa entre conexões, rollback e recuperação
por reabertura ou backup. Um teste inspeciona a cópia gerenciada para
confirmar a remoção física do verificador da fixture. O listener, a
provisão de credenciais, o limite de concorrência antes da leitura e o
prazo de sockets seguem para o incremento HTTP.
[Testes Rust](../../tests/durable/workflow_webhook.rs) ·
[Evidência](evidence/workflow-webhook-store.json) ·
[Checkpoint](../rades/workflow-webhook-store-state.json)
