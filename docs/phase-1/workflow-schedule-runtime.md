# Agendador local de workflows

`REDDINGTON_WORKFLOW_SCHEDULER=local` ativa a supervisão de
agendas UTC no servidor HTTP. A configuração exige autenticação
por `REDDINGTON_AUTH_FILE` com ao menos um operador. Sem a
variável, ou com o valor `off`, o servidor mantém o agendador
desativado. Outros valores impedem a inicialização.

O servidor agenda execuções tanto com `REDDINGTON_WORKER=local`
quanto com `REDDINGTON_WORKER=external`. No segundo modo, um
processo `reddington worker` no mesmo SQLite consome as
execuções. O worker dedicado não inicia supervisão. A admissão
usa a mesma fila do envio manual, com revisão fixada e execução
pura IR v1. A migração SQLite v20 do store continua vigente.
[Contrato](workflow-schedule-contract.md) ·
[Store Rust e migração](workflow-schedule-store.md)

## Cadência e recuperação

Uma consulta indexada de leitura detecta se há agenda vencida.
Com trabalho elegível, o store processa até 32 agendas por
passagem. O supervisor espera um segundo após uma passagem
inativa, uma passagem incompleta ou uma decisão de fila cheia.
Um lote cheio sem pressão de capacidade permite nova passagem
em 25 ms. Falhas de persistência produzem mensagem sanitizada e
esperas progressivas de 250 ms até oito segundos. Um passe
bem-sucedido reinicia esse intervalo.

Ao encerrar o servidor, a tarefa de supervisão é cancelada.
Transações de admissão já confirmadas mantêm a execução e o
cursor gravados. Uma falha transacional deixa a ocorrência
pendente para reavaliação assim que o servidor voltar. A chave
única por agenda e horário continua protegendo o processamento
concorrente e a reabertura do banco.
[Supervisor](../../src/workflow_schedule_supervisor.rs)

## Aceitação

O teste em loopback publica duas revisões e prepara a agenda
direto no banco de teste. Verifica os modos de ativação, a fila
cheia por envios manuais, uma falha injetada na escrita de evento
e a reversão da admissão. Depois da reinicialização, um worker
independente executa a revisão 1, embora a revisão 2 esteja
publicada. Outra reabertura confirma a identidade única da
ocorrência e sua decisão persistida.

A API autenticada para criar, habilitar e consultar agendas é o
próximo incremento.
[Teste de processo](../../tests/workflow_schedule_runtime_smoke.py) ·
[Evidência](evidence/workflow-schedule-runtime.json) ·
[Checkpoint](../rades/workflow-schedule-runtime-state.json)
