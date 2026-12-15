# ADR 0013 · Delegação supervisionada vinculada ao turno

**Estado** · Proposto para o recorte inicial da Fase 1.

O primeiro caso de delegação usa uma tarefa pura autorizada pelo
próprio login que iniciou o turno concluído. O limite de profundidade
é um. O contexto do worker consiste no argumento revisado e na
revisão da ferramenta. O registro permanece separado dos recibos
de inferência e das filas de workflows e de efeitos externos.

A separação conserva as semânticas existentes de cada fila. O
SQLite pode reutilizar transações curtas, prazo absoluto, geração de
reserva e gravação atômica de eventos. Um executor orientado por
modelo ou uma fila compartilhada de agentes exigiria contratos
adicionais para autoridade, orçamento e recuperação de contexto.
Esses mecanismos ficam para incrementos com necessidades verificadas.

Cancelamento e recuperação dependem da autoridade de sessão em
memória. O ledger durável resolve disputa e permite reconciliar um
worker perdido durante a sessão. A perda do servidor invalida a
autorização anterior. O backup preserva a trilha sanitizada e descarta
payload e reservas ativas.
[Contrato e aceitação](../phase-1/profile-agent-delegation-contract.md)

O schema v15 materializa os vínculos e reserva uma vaga por geração.
A limpeza de payload e a trilha de eventos compartilham a transação
que decide o estado. O adaptador de API deverá revalidar a autoridade
das sessões em cada operação e reconciliar o store após reiniciar o
proprietário dessas sessões.
[Store SQLite e evidência](../phase-1/profile-agent-delegation-store.md)

O dispatcher C59 usa uma autoridade de sessão por arquivo de banco.
A instância HTTP obtém uma trava consultiva antes de reconciliar a fila.
O worker consulta a sessão antes do cálculo e sob a transação de
conclusão. As duas funções puras usam o catálogo local, com execução
fora dos locks de sessão e banco.
[Despacho autenticado](../phase-1/profile-agent-delegation-dispatch.md)

O Studio usa o catálogo vinculado ao turno concluído pelo login
atual. A consulta emprega a mesma resolução de autoridade do
despacho. O navegador envia a aprovação somente depois da revisão
e abandona a consulta em andamento quando o operador muda de
contexto. [Revisão e acompanhamento](../phase-1/studio-agent-delegation.md)
