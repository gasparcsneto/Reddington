# ADR 0018 · Agenda para workflows puros locais

**Estado** · Proposta validada em modelo SQLite na Continuidade 079.

O horário de uma agenda UTC pode admitir uma execução no
motor local quando um operador tiver fixado a revisão de uma
publicação pura, a habilitação estiver vigente e a instância
tiver ativado o agendador. O primeiro recorte reutiliza o
validador e o executor IR v1. A versão mais recente do
workflow pode mudar sem alterar a publicação escolhida.

A chave de admissão associa agenda e horário. A fila e a
identidade da admissão compartilham a transação de cursor.
Uma chave manual permanece no seu próprio espaço. Em fila
cheia, preservar o cursor permite reavaliar a agenda depois
que houver capacidade. A política de atraso pode então
descartar a janela ou coalescer o horário mais recente.
Esse recorte evita manter uma segunda fila de candidatos.

A pausa e a revogação impedem novas admissões. Cancelar
execuções já admitidas continua sendo uma operação da fila.
No backup gerenciado, as agendas ficam pausadas enquanto
execuções e histórico são preservados. Na restauração, a
habilitação de uma agenda requer nova ação de operador.
[Contrato e aceitação](../phase-1/workflow-schedule-contract.md) ·
[Contrato da agenda de perfil](0016-profile-routines.md) ·
[Contrato de runtime](0004-runtime-contracts.md)

A Continuidade 080 aplica o contrato no SQLite v20. O
planejamento usa a mesma aritmética UTC das rotinas.
A admissão compartilha validação de publicação, capacidade
e gravação da fila com os caminhos existentes. A cópia
de backup conserva as execuções e pausa as agendas.
[Store Rust e migração](../phase-1/workflow-schedule-store.md)

A Continuidade 081 integra a agenda ao servidor HTTP como
opção explícita com identidade de operador. A cadência usa
leitura antes de adquirir a escrita, limita lotes e desacelera
na fila cheia. A validação em loopback exercita a transação,
a reinicialização e um worker independente consumindo a
revisão fixada. O contrato de administração HTTP permanece
no próximo incremento.
[Runtime e aceitação](../phase-1/workflow-schedule-runtime.md)
