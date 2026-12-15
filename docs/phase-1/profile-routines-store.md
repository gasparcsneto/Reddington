# Persistência de rotinas por perfil

A migração v18 do SQLite cria tabelas de definição, mudanças
manuais, decisões de planejamento e ocorrências. A definição
pertence a um perfil e usa a mesma autoridade de sessão dos
objetivos e quadros. As chaves podem coincidir em perfis distintos.
O store recebe o relógio confiável como parâmetro. As operações
manuais consultam esse provedor dentro da transação e novamente
antes do commit para permitir a revalidação de autoridade.
[Contrato](profile-routines-contract.md) ·
[Implementação Rust](../../src/profile_routines.rs)

## Escrita e planejamento

`create_routine` grava a rotina pausada na revisão 1.
`change_routine` exige a revisão esperada e grava a alteração
e o evento na mesma transação. Um perfil configurado no servidor
é condição para `plan_due_routines`. O planejador lê até 32
rotinas vencidas em ordem de horário e chave. Seleção, cursor,
decisão, contagem de perdas e recibo fazem parte da mesma escrita.
O intervalo é calculado a partir da âncora UTC. Um índice parcial
cobre a seleção das rotinas vencidas.

A chave de ocorrência combina rotina e horário UTC. Uma decisão e
um recibo apontam para a revisão da configuração que os produziu.
O cursor avançado permanece após pausa, substituição e reinício.
Duas conexões concorrentes obedecem à ordem de escrita do SQLite.
O backup gerenciado conserva os dados e cursores da última
transação nele presente. Na reabertura, a mesma janela já gravada
no backup não gera outra ocorrência.

## Leitura

`routines` lista definições pela chave dentro do perfil.
`routine_snapshot` lê definição, eventos de configuração,
decisões e ocorrências em um snapshot SQLite. Cada histórico
recebe seu cursor. Revisão ordena os eventos, o primeiro horário
da janela ordena as decisões e o horário agendado ordena os
recibos. As consultas aceitam de 1 a 100 itens por página de
cada coleção. Zero é um horário UTC válido, inclusive como
cursor. A trilha interna guarda a referência do ator. As
projeções devolvidas ao membro excluem esse campo e qualquer
texto livre ou material de execução.

## Verificação

Oito testes Rust exercitam migração v17 para v18 com dados Kanban
existentes, identidades e perfis vizinhos, revisão, relógio
regressivo, janela de 100.001 horários, limites, concorrência,
reinício, falha de auditoria, revalidação de autoridade e
recuperação pelo backup. A fixture de migração reabre o banco
por `SqliteStore::open`. O teste concorrente usa duas conexões ao
mesmo banco físico.
[Testes de integração Rust](../../tests/durable/profile_routines.rs) ·
[Evidência](evidence/profile-routines-store.json)

O próximo incremento é a API autenticada. O store já oferece
planejamento sob chamada explícita. A cadência do supervisor
local e a interface gráfica têm tarefas próprias. Os registros
produzidos são inertes. HE-026 permanece pendente.
[Roadmap](../../ROADMAP.md) ·
[Checkpoint](../rades/profile-routines-store-state.json)
