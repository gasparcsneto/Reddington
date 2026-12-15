# Store Rust de agendamento de workflows

A migração SQLite v20 acrescenta agendas, revogações de
elegibilidade agendada, eventos de configuração, decisões e
identidades de admissão. Ela conserva as publicações, os
passos e as execuções da v19. Uma agenda nova começa pausada.
O store exige autoridade de operador e recebe o relógio
confiável como parâmetro. Alterações verificam a autoridade
novamente antes do commit quando o relógio fornecido pelo
chamador revalida a sessão.
[Contrato da agenda](workflow-schedule-contract.md) ·
[Store Rust](../../src/workflow_schedule.rs)

## Admissão e histórico

A agenda fixa uma publicação. O store reaplica o validador
nativo IR v1 para aceitar apenas workflows puros. Uma
revogação se aplica à elegibilidade agendada daquela revisão.
Ela conserva as execuções já admitidas e a entrada manual.
Uma alteração de horário ou vínculo exige que a agenda esteja
pausada e que a revisão esperada da configuração coincida.

O método explícito `plan_workflow_schedules` pede autorização
do servidor e avalia até 32 agendas por passagem. A
admissão agendada reaproveita o contador da fila e a
gravação de execuções, passos e eventos da entrada manual.
O cursor, a decisão e a identidade da ocorrência são
escritos na mesma transação SQLite. Cada decisão agendada
identifica a revisão da agenda que admitiu a execução.
A identidade usa a chave interna da agenda e o horário UTC.
As chaves manuais existentes permanecem disponíveis.

Com a fila cheia, a agenda conserva o cursor. Quando há
capacidade novamente, o cálculo reaplica a política de
horário e pode admitir o candidato ou encerrar a janela
por atraso. O método não cria uma fila separada de
execuções aguardando admissão. O histórico combina a
configuração e uma página ordenada de até 32 decisões no
mesmo snapshot. Uma decisão publicada inclui o ID da
execução correspondente. A trilha de configuração fica
interna.
[Admissão compartilhada](../../src/sqlite.rs)

## Backup e verificação

O backup gerenciado mantém execuções e decisões. Ele grava
as agendas pausadas na cópia, preservando o último horário
processado. Na reabertura, a agenda exige nova habilitação
de operador. A cópia não muda a agenda do banco original.

Oito testes Rust verificam migração da v19, autoridade,
validação IR v1, revisão fixada, execução pelos passos
normais da fila, revogação agendada, capacidade compartilhada,
concorrência, rollback, reabertura, coalescência e backup. O
teste de falha confirma a reversão conjunta das tabelas de
passos, execuções, evento e agenda. As regressões de processo
cobrem a execução manual por workers, o despacho MCP isolado
e a supervisão de rotinas.

A admissão por agenda está disponível em chamada explícita
ao store. O próximo incremento integra a cadência e a
configuração ao runtime local.
[Testes Rust](../../tests/durable/workflow_schedule.rs) ·
[Evidência](evidence/workflow-schedule-store.json) ·
[Checkpoint](../rades/workflow-schedule-store-state.json)
