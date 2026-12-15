# ADR 0014 · Objetivos persistentes por perfil

**Estado** · Proposta validada em modelo de referência na Continuidade 061.

Um objetivo é dado durável do perfil, acessível por uma sessão
autenticada daquele perfil. A definição e a máquina de estados
ficam no SQLite. Uma transação curta verifica a revisão e grava
estado e evento juntos. A definição permanece estável durante
o estado ativo. Concluir exige confirmação explícita sobre
a revisão atual.

Guardar o objetivo na sessão lógica vincularia sua vida à do
provedor de inferência e exigiria reconciliar identidades a cada
troca de transportador. O escopo por perfil reutiliza a identidade
existente e permite retomar após reinício do servidor. Manter
objetivos e execução em armazenamentos acoplados teria de resolver
agendamento, orçamento de modelos e recuperação antes da primeira
operação útil. O registro SQLite já permite demonstrar revisão
concorrente e trilha durável com a persistência disponível.

Uma futura rotina, workflow ou agente recebe autorização própria
antes de usar a revisão de um objetivo. O campo de estado ativo
representa o objetivo registrado. Reservas, checkpoints de execução
e dependências de Kanban pertencem às suas respectivas interfaces.
[Contrato e aceitação](../phase-1/profile-goals-contract.md) ·
[Contratos de runtime](0004-runtime-contracts.md)

A Continuidade 062 materializa a decisão no esquema SQLite v16.
O índice único de perfil e chave e o histórico por revisão
sustentam páginas limitadas. O backup gerenciado preserva os
registros do objetivo e a trilha. O adaptador HTTP vai fornecer
ao store a autoridade derivada de um login vigente.
[Store e testes](../phase-1/profile-goals-store.md)

A Continuidade 063 liga o store à sessão viva no adaptador HTTP.
A rota mantém o vínculo de autoridade durante a operação e o
store verifica o prazo do login antes de confirmar a transação.
Novas sessões no perfil recuperam o estado confirmado.
[API autenticada](../phase-1/profile-goals-api.md)

A Continuidade 064 apresenta objetivos no Studio. A interface usa a
revisão da API para cada comando e carrega a versão atual quando
recebe um conflito. A confirmação de conclusão fica vinculada à
revisão apresentada ao membro do perfil.
[Studio e evidência](../phase-1/studio-profile-goals.md)
