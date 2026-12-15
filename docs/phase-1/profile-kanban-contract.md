# Kanban local por perfil

A Continuidade 065 especifica quadros privados, cartões com
transições manuais e dependências dentro do quadro. O comportamento
de referência do Hermes v1.0.3 foi catalogado no SHA
`0d1146454c1f98757ec420f14ab480c29dc8367e`. A auditoria delimitada
do datastore do Hermes informa o recorte. O modelo abaixo é
uma implementação independente da especificação do Reddington.
[Inventário Hermes](../../audit/hermes/README.md) ·
[Matriz HE-031](../../audit/feature-parity/matrix.csv)

## Autoridade e identidade

O adaptador obtém conta e perfil do mesmo login vigente. Cada
chave de quadro pertence a um perfil. Cada chave de cartão
pertence a um quadro. Login de operador, modo legado e perfis
vizinhos ficam fora desse escopo. Contas autorizadas no perfil
podem retomar o quadro de outra sessão. As consultas e mutações
resolvem o quadro pelo perfil e a chave antes de acessar seus
cartões. A relação de dependência usa chaves estrangeiras
compostas com o ID do quadro nas duas pontas.

O quadro e cada cartão têm título em uma linha, de até 160 bytes
UTF-8. A chave tem de 1 a 64 caracteres ASCII alfanuméricos,
hífen ou sublinhado. Valores vazios e caracteres de controle são
recusados. As chaves se mantêm estáveis. Um número interno por
quadro permite correlacionar eventos e cartões sem levar o
título ou a chave fornecida ao histórico. A ordenação inicial
usa a chave dentro da coluna. Personalização da ordem e
movimentação entre quadros exigirão contratos próprios.

## Estados e dependências

| Comando | Precondição | Estado ou efeito |
| --- | --- | --- |
| `create_board` | Chave de quadro livre no perfil | Cria o quadro na revisão 1. |
| `create_card` | Chave de cartão livre e capacidade disponível | Adiciona cartão `todo`. |
| `rename_card` | Cartão `todo` | Atualiza o título. |
| `add_dependency` / `remove_dependency` | Cartão dependente `todo` | Adiciona ou remove um pré-requisito do próprio quadro. |
| `start` | Cartão `todo` e todos os seus pré-requisitos `done` | `in_progress`. |
| `pause` | Cartão `in_progress` | `todo`. |
| `complete` | Cartão `in_progress` e `confirmed: true` | `done`. |
| `cancel` | Cartão `todo` ou `in_progress` e `confirmed: true` | `cancelled`. |

Os estados `done` e `cancelled` são terminais. A definição e
as dependências ficam estáveis em andamento. Para editar, pause o
cartão. A prontidão é calculada a partir dos estados atuais
dos pré-requisitos. A apresentação pode mostrar `blocked`
quando um cartão `todo` tem algum pré-requisito pendente ou
cancelado. Concluir o último pré-requisito torna o cartão
elegível para iniciar. O início continua manual. Quando um
pré-requisito é cancelado, seus dependentes esperam até uma
decisão explícita de remover a dependência. Um cartão já
cancelado fica indisponível para uma dependência nova.

A seta `C exige P` aponta do dependente para o pré-requisito.
Antes de criar a seta, a transação caminha a partir de `P`
pelas dependências existentes. Se alcançar `C`, recusa.
O caso `C = P` também é recusado. A chave composta impede
repetir a mesma seta. O percurso deduplica vértices com
`UNION` na consulta recursiva. O limite inicial de 256 cartões,
1.024 setas por quadro e 16 pré-requisitos diretos por cartão
delimita as leituras e as validações nesse primeiro recorte.
Os limites foram exercitados no modelo, sem medição de
desempenho do produto.

## Revisão, histórico e recuperação

Cada comando após criar o quadro inclui a revisão esperada
do quadro. A revisão é inteira e cabe com precisão no JSON
do navegador, de 1 a 2⁵³−1. A mutação de estados ou setas,
a atualização condicional da revisão e a inserção do evento
usam uma transação de escrita imediata. Se a gravação do
evento falhar, a transação reverte os três efeitos. Duas
conexões com a mesma revisão competem por uma única mudança
confirmada. Uma nova tentativa usa a revisão relida e
reavalia o grafo. A resposta ao cliente ocorre após o commit.

A trilha registra revisão, comando enumerado, estado,
instante do servidor e referências internas de cartão.
A conta autenticada fica na auditoria interna. A projeção
de eventos para o perfil omite a conta, títulos, chaves
informadas e credenciais. Os horários não regridem quando
o relógio é ajustado. A revisão ordena os eventos.

A consulta combinada usa o mesmo snapshot SQLite para o
quadro, cartões, setas e eventos. No store Rust, a projeção
de eventos terá paginação por revisão. Ao reabrir o banco,
o membro do perfil recupera o último grafo confirmado.
Se a confirmação do servidor se perder, o cliente consulta
a chave e a revisão antes de reapresentar um comando.

Os cartões descrevem trabalho. Movê-los registra estado e
auditoria. Filas, reservas de workers, workflows, rotinas e
delegação têm autoridade e recuperação próprias. A
integração futura pode referenciar a revisão do quadro
somente sob um contrato explícito.

## Casos de aceitação

| Caso | Resultado no modelo |
| --- | --- |
| Autoridade | Perfil vizinho e operador recusados. Novo login do perfil retoma. Chave estrangeira composta recusa ligação entre quadros. |
| Prontidão | Um grafo em diamante desbloqueia o dependente após ambos os pré-requisitos. Cancelamento não satisfaz a condição e a remoção explícita pode recuperá-la. |
| Concorrência | Só uma das setas opostas é confirmada na mesma revisão. Tentar a outra na revisão atual recusa o ciclo. |
| Recuperação | Falha injetada no evento reverte aresta e revisão. Reabrir mantém o último snapshot confirmado. |
| Entrada e limites | Comando desconhecido, revisão malformada, título fora dos limites, chave inválida e lotação são recusados. |
| Auditoria | A projeção tem campos enumerados e referências internas, sem texto privado nem conta. |

O próximo incremento implementa a migração e as operações no
store Rust. A autenticação viva no HTTP e a interface visual
serão verificadas em incrementos próprios.
[Modelo executável](../../tests/test_profile_kanban_contract.py) ·
[Evidência](evidence/profile-kanban-contract.json) ·
[ADR](../decisions/0015-profile-kanban.md)
