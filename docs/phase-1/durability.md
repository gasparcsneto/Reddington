# Durabilidade · contratos e testes de aceitação

Cada teste usa relógio controlável, persistência temporária e efeitos sintéticos. Cada cenário diferencia confirmação durável, envio de mensagem, confirmação do receptor e efeito externo. SQLite é o primeiro adaptador do contrato.

| ID | Capacidade | Protocolo e invariantes | Cenário de aceitação |
|---|---|---|---|
| D01 | Execução durável | Fixar revisão, guardar entrada e primeira posição antes de confirmar submissão. Estado e eventos confirmam juntos. | Matar processo após resposta de fila, reabrir DB e completar com mesma revisão e entrada. |
| D02 | Heartbeat | Worker anuncia presença por lease renovável. Renovação condicionada a run, nó, epoch atual e prazo vigente. Uma renovação recusada manda descartar o resultado. | Renovação vigente prolonga prazo. Após expirar, heartbeat atrasado falha e não ressuscita o epoch. |
| D03 | Lease | Claim incrementa epoch. Comando mutável de worker exige epoch, estado leased e relógio da autoridade. | Dois workers disputam item, um vence. Após retomada, commit do primeiro é rejeitado. |
| D04 | Recuperação automática | Scanner retoma leases vencidos com tentativa restante. Operação externa de destino não conciliável exige bloqueio explícito em vez de replay cego. | Interromper worker em nó puro; run retoma no checkpoint. Simular efeito externo sem recibo e inspecionar estado de reconciliação. |
| D05 | Chave idempotente | Identidade por workflow e chave na submissão. Receptores cooperantes guardam chave de efeito, payload e recibo na própria fronteira transacional. | Repetir antes e depois do restart produz mesmo run. Repetir com outro payload gera conflito. Provar um único efeito confirmado no sink cooperante. |
| D06 | Outbox transacional | Transição e evento na mesma transação. Relay usa cursor/ACK independentes e pode republicar. Deduplicar por sequência. | Crash entre commit e publicação preserva evento; crash após publish e antes de ACK permite repetição com consumo idempotente. |
| D07 | Dead letter | Esgotar tentativas ou falha permanente termina em estado pesquisável e mantém causa redigida. Reprocessamento explícito cria nova tentativa autorizada ou run vinculado. | Expirar todos os leases e confirmar estado terminal, causa e ausência de claims adicionais. |
| D08 | Checkpoint por nó | Gravar saída antes de liberar filhos. Manter dados na revisão e no run correspondentes. | Interromper após commit de A e antes de B. Retomar sem executar A uma segunda vez. |
| D09 | Compensação | Compensadores declarados separadamente, com pré-condições e recibos. Ordenar em sentido reverso às dependências confirmadas. Podem falhar e requerer intervenção. | A e B confirmam, C falha. Compensar B antes de A. Registrar falha de compensação e preservar recibos. |
| D10 | Replay | Usar novo run, mesma revisão e entrada ou fixture aprovada. Padrão para efeitos externos é simulação. Execução real exige autorização e chaves próprias. | Editar workflow depois de executar; replay conserva a revisão. O replay simulado não toca o destino. |
| D11 | Backpressure | Limites de runs abertos e de payload validados na admissão. Reservar capacidade de forma atômica. | Encher backlog e receber 429; concluir um run e admitir outro. Cargas simultâneas não ultrapassam o limite. |
| D12 | Agendamento adaptativo | Quotas por executor e projeto, fairness e prioridades. Ajustar a concorrência pelo backlog, latência e pressão, com limites e histerese. | Reduzir a janela quando o destino satura, recuperar progressivamente e evitar starvation entre projetos. |

Entrega **at-most-once** evita reaplicar uma tentativa após estado incerto e pode perder trabalho. Entrega **at-least-once** refaz trabalho sem confirmação e admite tentativas duplicadas. Resultado **efetivamente único** decorre de operações idempotentes ou da transação que une efeito e marca de deduplicação. Para efeitos externos arbitrários, o motor registra incerteza e exige reconciliação. Uma confirmação HTTP isolada não fecha a janela de crash no destino.

A fatia local usa nós puros, retomada de lease, checkpoint e replay de eventos. D09, as condições de terceiro de D04/D05, relay externo de D06, replay operacional de efeitos de D10 e adaptação ampla de D12 exigem os próximos incrementos. Registre casos efetivamente executados junto ao SHA. [Núcleo](core-spec.md)
