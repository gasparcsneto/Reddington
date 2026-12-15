# Store de objetivos persistentes

A migração SQLite v16 acrescenta `profile_goals` e
`profile_goal_events` ao motor Rust. O store cria e lê objetivos
pelo escopo de perfil, aplica comandos com revisão esperada e
grava o evento na mesma transação imediata. O histórico apresenta
a revisão, o comando, o estado e o horário. A referência privada
à conta permanece no banco.

`GoalScope` exige perfil associado ao papel informado e uma
referência de conta válida. A aplicação deriva ambos da mesma
sessão vigente e mantém a autoridade durante a operação. A etapa
de API vai verificar esse vínculo sob a identidade autenticada.
O store já recusa acessos de outro perfil e serializa mutações
concorrentes com a mesma revisão.

As listas usam chave como cursor e omitem o critério. O histórico
usa revisão crescente como cursor e lê objetivo e eventos no
mesmo snapshot. Cada página aceita de 1 a 50 itens. O backup
gerenciado preserva a definição e o histórico em conjunto.
Objetivos ativos permanecem ativos após reabertura do arquivo.
A ativação registra estado e auditoria. Despacho e agendamento
terão seus próprios contratos.

Os testes Rust cobrem migração v15, isolamento, paginação, envelope
de comando, ciclo de vida, corrida de revisões, falha de auditoria
e recuperação do backup. O próximo incremento liga as operações
à autenticação viva e às rotas HTTP.
[Contrato](profile-goals-contract.md) ·
[Testes](../../tests/durable/profile_goals.rs) ·
[Evidência](evidence/profile-goals-store.json)
