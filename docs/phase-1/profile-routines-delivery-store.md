# Store Rust de entrega local de rotinas

O SQLite v19 acrescenta concessões revisionadas, decisões de
entrega e uma caixa de entrada do próprio perfil. A migração
conserva as ocorrências, agendas e cursores da v18. Ela cria
as tabelas sem produzir pendências para ocorrências antigas.

O perfil vem da autoridade de sessão usada pelo store de
rotinas. O único destino tem o formato fixo da caixa SQLite.
A API Rust aceita uma política tipada e a geração esperada
na autorização. Uma concessão nova exige a ausência de
concessão ativa. Autorizar e revogar verificam a sessão
novamente antes do commit quando o chamador fornece um
relógio que revalida o acesso. O histórico da concessão
preserva internamente as referências dos atores. A leitura
do perfil devolve geração, política e tempos de concessão
e revogação.
[Contrato](profile-routines-delivery-contract.md) ·
[Store Rust](../../src/profile_routine_delivery.rs)

## Captura, envio local e recuperação

A transação do planejador fixa a geração da entrega na escrita
da ocorrência. Sem concessão aplicável, registra estado
`silent`. O horário deve ser igual ou posterior à autorização.
A política `on_time` aceita eventos dentro da tolerância e
`all_occurrences` permite também recuperações. O cursor,
a ocorrência, a decisão de agenda e a decisão inicial de
entrega são gravados juntos.

O consumidor Rust recebe a lista de perfis permitidos pelo
servidor. Cada chamada processa até 32 pendências em ordem
de horário agendado e ID da rotina. Dentro da transação,
verifica se a geração fixada foi revogada e se a rotina
permanece habilitada na revisão de origem. Só uma pendência
elegível produz um item. As duas escritas compartilham a
chave `(id interno da rotina, horário agendado)`. A
serialização das escritas no SQLite determina o resultado de
uma corrida entre revogação e entrega. Uma reabertura lê o
estado comprometido sem publicar outra linha.

A consulta da caixa aceita páginas de 1 a 32 itens por
cursor numérico. O item contém ID, chave da rotina, horário
agendado, tipo e horário de publicação. A projeção omite
texto livre, identidade do ator e referências internas da
concessão. As consultas e restrições do SQLite preservam o
isolamento por perfil.

## Backup gerenciado

O backup conserva as ocorrências, os itens publicados e as
decisões. Na cópia, concessões ativas ficam revogadas com o
motivo `backup`. Pendências mantêm a geração fixada e serão
encerradas como revogadas pelo consumidor. Um novo aceite
explícito no banco restaurado vale para novas ocorrências
e não reabre as pendências anteriores. A operação de backup
preserva a autoridade do banco original.
[Implementação do backup](../../src/backup.rs)

## Verificação

Oito testes Rust cobrem migração v18 para v19, política,
escopo, revogação, mudança de revisão, dois consumidores,
corrida com revogação, rollback de captura e publicação,
reabertura, paginação e recuperação por backup. O backup de
teste conserva a caixa e fecha a autorização na cópia.
Os testes do modelo C74 continuam como referência de
aceitação independente.

A entrega é exercitada por chamada direta ao store.
O próximo incremento conecta o consumidor ao supervisor
local. A autorização e a caixa via HTTP estão previstas
em incremento posterior.
[Testes Rust](../../tests/durable/profile_routine_delivery.rs) ·
[Evidência](evidence/profile-routines-delivery-store.json) ·
[Checkpoint](../rades/profile-routines-delivery-store-state.json)
