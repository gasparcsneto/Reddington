# ADR 0016 · Planejamento durável de rotinas

**Estado** · Proposta validada em modelo SQLite na Continuidade 069.

A primeira versão agenda instantes por âncora UTC e intervalo
fixo. A aritmética inteira define a fase e os limites sem
depender de uma base de regras de fusos. Expressões de calendário
terão um contrato separado para horário de verão, mudanças nas
regras locais e instantes ambíguos.

Após uma interrupção, o lote agrega horários anteriores e avalia
o mais recente para cada rotina. Gravar uma ocorrência para cada
horário perdido preservaria todos os acionamentos, mas faria o
trabalho depender da duração da interrupção. O lote de 32 e o
cálculo aritmético limitam a escrita por consulta. O histórico
registra quantas ocorrências a janela descartou. `skip` é o
padrão e a recuperação de até 24 horas requer escolha explícita.

O cursor, a decisão e a ocorrência são persistidos na mesma
transação SQLite. Uma revisão protege as mudanças manuais e uma
chave única pelo horário protege as ocorrências sob reinício e
concorrência. O último horário considerado segue com a rotina
após editar a agenda. A decisão registra a revisão que estava
vigente no commit.

O planejador só registra ocorrências de perfis habilitados. O
registro não autoriza chamadas de ferramentas, agentes ou
serviços. A futura entrega terá uma política de autorização,
deduplicação e limites independente da formação da agenda.
[Contrato e aceitação](../phase-1/profile-routines-contract.md) ·
[Contratos de execução](0004-runtime-contracts.md)

A Continuidade 070 aplica a decisão no SQLite v18. A migração
conserva os quadros existentes. O histórico usa cursores
independentes por revisão ou horário. O recibo e a decisão
referenciam a revisão gravada. O backup gerenciado conserva o
próximo horário e as ocorrências já gravadas dentro do snapshot.
[Store Rust e testes](../phase-1/profile-routines-store.md)

A Continuidade 071 expõe configuração e histórico por HTTP com
sessão de membro vigente. A API controla comandos manuais e
projeta coleções com cursores distintos. O supervisor interno
continua responsável pela futura cadência de planejamento.
[Rotas e validação de loopback](../phase-1/profile-routines-api.md)

A Continuidade 072 ativa o planejamento inerte no servidor
HTTP por lista explícita de perfis autenticados. A consulta
ociosa usa o índice de vencimento sem iniciar escrita. A passagem
limita o lote por perfil e espera de forma progressiva após falhas.
O cursor SQLite governa a retomada após reinício.
[Supervisor e recuperação](../phase-1/profile-routines-supervisor.md)

A Continuidade 073 apresenta agenda UTC no Studio. O membro
seleciona a política de perdas, usa comandos revisionados e
consulta três históricos com paginação independente. A
formação da agenda continua separada da entrega.
[Studio de rotinas](../phase-1/studio-profile-routines.md)
