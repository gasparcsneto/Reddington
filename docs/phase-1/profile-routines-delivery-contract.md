# Contrato de entrega local condicionada de rotinas

A agenda produz ocorrências com horário, revisão e motivo de
planejamento. A entrega tem uma autorização própria por rotina.
Seu primeiro destino proposto é a caixa de entrada SQLite
`profile_inbox`, restrita ao perfil dono da agenda. A entrega
registra uma linha com campos fixos. Ela não executa o conteúdo
da rotina, chama modelos ou ferramentas, nem envia dados para
outros perfis ou transportes.
[Contrato da agenda](profile-routines-contract.md) ·
[ADR 0017](../decisions/0017-profile-routine-delivery.md)

## Autorização e condição

O perfil vem da sessão vigente de membro. Criar ou revogar a
autorização exige essa autoridade e a geração esperada. A
primeira concessão tem geração 1. Uma concessão revogada
permanece na trilha interna. A nova concessão recebe a geração
seguinte. Trocar a política exige revogar a concessão anterior
e optar novamente. Toda configuração nova começa sem entrega.

Ao registrar uma ocorrência, a transação também fixa uma
decisão de entrega. A concessão precisa estar vigente e o
horário agendado precisa ser igual ou posterior ao instante da
concessão. Horários anteriores ficam silenciosos mesmo quando
o planejador só os descobre depois da habilitação. A escolha
da política filtra o tipo da ocorrência.

| Política | Ocorrências elegíveis |
| --- | --- |
| Sem concessão | Nenhuma |
| `on_time` | Somente ocorrências `scheduled`, dentro da tolerância |
| `all_occurrences` | Ocorrências `scheduled` e `catch_up` |

A decisão inicial é `silent` ou `pending`. Uma ocorrência
pendente fixa a geração que a autorizou e conserva a revisão
da agenda registrada na origem. O cadastro do contrato
preserva as ocorrências anteriores. Nenhuma delas recebe
uma decisão de entrega retroativa.

## Consumo, concorrência e falhas

O consumidor local só processa perfis permitidos na configuração
do servidor. A retirada de um perfil dessa lista impede
novas publicações enquanto estiver fora dela. Para invalidar
as pendências da concessão, revogue-a. A leitura da caixa de
entrada exige uma sessão vigente do perfil.

O lote considera até 32 pendências de um perfil em ordem
de horário e ID interno da rotina. Na mesma transação que
publica o item, o consumidor verifica a geração fixada e
a revisão da agenda. As transições de uma pendência são
terminais:

| Condição na escrita | Estado |
| --- | --- |
| A geração fixada foi revogada | `revoked` |
| A rotina está pausada ou mudou de revisão | `schedule_changed` |
| A geração e a revisão permanecem válidas | `delivered` |

O consumidor publica uma linha somente na transição para
`delivered`. Um item gravado continua no histórico após
revogação posterior. Uma agenda única esgotada permanece
habilitada e pode entregar sua ocorrência. Uma pausa seguida
de reativação gera nova revisão. A pendência da revisão
anterior continua inelegível. Uma nova geração jamais substitui
a geração fixada de uma pendência anterior.

A chave do registro é `(id interno da rotina, horário UTC
agendado)`. As restrições de unicidade e a escrita imediata
do SQLite ordenam entregadores concorrentes e também ordenam
revogação e entrega. Se a publicação fizer commit primeiro,
o item consta do histórico. Se a revogação fizer commit
primeiro, a pendência é encerrada sem publicar. Qualquer
falha na atualização do lote reverte seus itens e transições.
Após reinício, o consumidor volta ao estado gravado. A garantia
de unicidade cobre a caixa de entrada neste banco transacional.

## Projeção e aceitação

A caixa projeta um ID de paginação, a chave da rotina, o tipo,
o horário agendado e o horário de publicação. O cursor usa a
ordem de inserção. Cada página contém até 32 itens do perfil.
Chaves de perfil, identidade do ator, títulos, conteúdo livre
e saídas de execução ficam fora da projeção.

O modelo SQLite reutiliza as fixtures de horários e
autorização do Reddington. Um gatilho no modelo fixa a decisão
na própria escrita da ocorrência. O futuro store pode fazer
essa escrita explicitamente na mesma transação. Os 11 testes
cobrem silêncio, horários anteriores à concessão, filtros,
isolamento, revogação, reabilitação, concorrência, limites
da trilha, falha transacional e reinício. A falha ao registrar
a decisão também reverte a ocorrência e seu cursor.

A pesquisa aproveitou HE-026 do Hermes Agent v1.0.3 no SHA
`0d1146454c1f98757ec420f14ab480c29dc8367e`. A auditoria
upstream anterior mede entrega simulada em casos delimitados.
O contrato do Reddington seleciona a caixa de entrada local
e testa essa semântica em um modelo próprio. O próximo
incremento é o store Rust. O planejador, a API e o Studio em
produção continuam trabalhando com ocorrências inertes.
[Modelo e testes](../../tests/test_profile_routines_delivery_contract.py) ·
[Evidência](evidence/profile-routines-delivery-contract.json) ·
[Matriz de paridade](../../audit/feature-parity/matrix.csv) ·
[Evidência upstream](https://github.com/NousResearch/hermes-agent/blob/0d1146454c1f98757ec420f14ab480c29dc8367e/tests/cron/test_cron_delivery_redaction.py)
