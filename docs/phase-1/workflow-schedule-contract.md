# Contrato de agendamento de workflows puros locais

O agendador proposto admite execuções na fila local a partir de
uma agenda UTC. O primeiro recorte usa workflows de IR v1 já
validados pelo motor. A publicação deve ter a entrada
`Manual` e pode conter nós `Set` puros. O agendador propõe
uma nova origem de admissão para o mesmo formato de workflow.
As regras de grafo, a fila e o executor local continuam
responsáveis por validar a publicação e executar seus passos.
[Semântica dos workflows](core-spec.md) ·
[Admissão existente](../../src/sqlite.rs) ·
[ADR 0018](../decisions/0018-local-workflow-schedule.md)

## Publicação, autoridade e revisão

Um operador autenticado cria a agenda pausada, escolhe o ID
do workflow e vincula uma revisão publicada específica. As
mudanças da agenda usam a revisão esperada. A primeira revisão é
1. Habilitar, pausar ou trocar a publicação incrementa essa
revisão. A troca de horário ou publicação exige pausa.
Publicar outra revisão do workflow conserva o vínculo já revisado.
A admissão sempre fixa o ID e a revisão escolhidos, mesmo que
o workflow tenha uma versão mais recente.

Habilitar exige uma publicação pura e vigente. A execução
do agendador exige consentimento explícito na configuração
do servidor. O operador pode revogar a elegibilidade
agendada de uma publicação. Quando o cursor revogado for
avaliado, o agendador registra `revoked` e encerra o cursor.
O operador pode pausar a agenda e escolher outra publicação.
Trabalhos admitidos antes do commit de revogação continuam
sob o ciclo normal da fila. Pausa e revogação impedem novas
admissões pela configuração anterior. O recorte usa a
autoridade de operador já existente para workflows.

## Relógio e capacidade

A agenda usa âncora UTC em milissegundos, disparo único ou
intervalo fixo de um minuto a 365 dias, e tolerância de
0 a 60 segundos. O formato de horário e a política de perdas
seguem o contrato de rotinas. O próximo horário ao habilitar
considera o relógio confiável, o último horário de alteração
e o último horário processado. Horários anteriores à nova
habilitação não voltam ao cursor.

| Situação na avaliação | Resultado |
| --- | --- |
| Mais recente dentro da tolerância com publicação vigente | `scheduled` |
| Mais recente fora da tolerância, com recuperação configurada, atraso de até 24 horas e publicação vigente | `catch_up` |
| Horários fora da política de atraso | `skipped` |
| Publicação revogada | `revoked` e cursor esgotado |
| Horário elegível com a fila cheia | `capacity` e cursor preservado |

A avaliação seleciona até 32 agendas ordenadas por próximo
horário e chave. Abre no máximo uma execução por agenda na
passagem. Horários anteriores do mesmo intervalo são
contabilizados em uma decisão compacta. A fila existente
admite até 128 execuções abertas, incluindo as manuais.
Sob capacidade esgotada, o horário elegível fica sem decisão
terminal e o cursor não avança para aquela agenda. A próxima
passagem reavalia a janela com o relógio corrente. O candidato
pode perder elegibilidade com o atraso ou ser substituído pelo
horário mais recente conforme a política de coalescência.
[Aritmética da agenda](profile-routines-contract.md) ·
[Limite da fila](../../src/model.rs)

## Registro transacional

A identidade da admissão é `(id interno da agenda, horário
UTC agendado)`, armazenada separadamente das chaves de
idempotência manuais. O registro associa a revisão da agenda, a
execução e a revisão de publicação. A entrada inicial tem
campos fixos:

```json
{"trigger":{"kind":"schedule","schedule_key":"daily","scheduled_ms":120000}}
```

O contrato exige uma transação para identidade, fila,
passos iniciais, evento de admissão e avanço do cursor.
O modelo representa a fila e o evento sem executar passos.
A implementação deverá aproveitar as operações de admissão
existentes com a mesma transação, mantendo os controles de
capacidade e proveniência. Uma falha em qualquer escrita
reverte a passagem. Após o commit, outro agendador relê o
cursor e não admite outra execução para o mesmo horário.
A concessão de trabalho aos workers conserva os mecanismos
de lease, checkpoint e cancelamento já documentados.
[Durabilidade da execução](../decisions/0004-runtime-contracts.md)

Uma cópia de backup gerenciado conserva a fila admitida,
as decisões, as identidades e os cursores altos. As agendas
ficam pausadas na cópia. Após restaurar, a retomada exige
habilitação explícita por operador e segue o relógio de
retomada. O banco original conserva sua configuração.
A pausa de agendas no backup se aplica a novas admissões.
As execuções existentes seguem a política de recuperação
do motor.

## Aceitação

Os 11 testes do modelo verificam escopo de operador e
ativação pelo servidor, pureza, vínculo de revisão, pausa,
revogação, concorrência e reinício, rollback do evento,
coalescência de 100.001 horários, capacidade compartilhada
com execuções manuais, namespace de origem, ordem de lote e
restauração. As publicações sintéticas representam o
resultado do validador de grafo existente. O modelo não roda
os workflows nem muda a fila Rust.

N8-018 foi estudado na referência n8n 3.5.6, SHA
`e0804bab8702a0a0313b632e4180f3a3cfff4226`. A evidência
upstream é estática. O recorte do Reddington usa
implementação independente e semântica UTC própria.
Expressões de calendário civil, fusos, polling e serviços
externos ficam fora deste contrato. O próximo incremento
implementa store e migração Rust.
[Modelo SQLite](../../tests/test_workflow_schedule_contract.py) ·
[Evidência](evidence/workflow-schedule-contract.json) ·
[Matriz N8-018](../../audit/feature-parity/matrix.csv) ·
[Coordenação upstream](https://github.com/n8n-io/n8n/blob/e0804bab8702a0a0313b632e4180f3a3cfff4226/docs/backend/coordination.md)
