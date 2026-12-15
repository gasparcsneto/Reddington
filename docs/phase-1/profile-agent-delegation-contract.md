# Delegação supervisionada no próprio perfil

**Estado** · Proposta C57 sobre `dd8d20ba6398519bf6457d100356ad5d79d241e2`.
O recorte inicial permite aprovar uma tarefa pura após um turno local
concluído. A tarefa tem um executor determinístico e um recibo durável.
A inferência do agente pai continua no contrato atual. O modelo de
referência exercita o contrato em SQLite.
[Turnos por perfil](profile-inference-contract.md) · [Provedor e ferramentas locais](../../src/agent.rs)

## Autorização e contexto

O operador habilita a capacidade para perfis cadastrados. A operação
exige a mesma sessão de login que iniciou o turno pai, no mesmo perfil
e sessão lógica. O servidor confirma o recibo local em estado
`succeeded` e o vínculo ao login. Outra conta no mesmo perfil,
uma nova sessão de login, conta operadora ou modo legado ficam fora
desse escopo. Operadores podem configurar a capacidade. A autorização
de execução permanece com o titular do login.

O Studio mostra a ferramenta, a sua revisão e o argumento exato antes
de enviar uma solicitação explícita de aprovação. O servidor autentica
essa operação sob a sessão viva. O booleano de aprovação é parte do
contrato HTTP e não demonstra presença humana diante de um cliente
autenticado automatizado. Saídas do modelo, conteúdo de memória,
skills e eventos são dados e jamais abrem uma nova delegação por si.

O worker recebe apenas o argumento revisado e o identificador interno
do handler. A seleção é restrita a `core/math.sum` e
`core/text.uppercase` do catálogo local versionado. O argumento de soma
contém até 128 inteiros assinados de 64 bits, com soma verificada a cada
passo. O argumento de caixa alta tem até 2.048 bytes UTF-8. O despacho usa
a revisão aprovada do contrato da ferramenta, incluindo schema, versão
do manifesto e revisão do executor. Rede, shell, sistema de arquivos,
MCP, segredos, memória, skills, efeitos externos e delegação recursiva
ficam fora das capacidades da tarefa. O recibo pai vincula a
proveniência. Seu prompt, seu resultado e seu contexto não entram na tarefa.

## Interface proposta

| Recurso | Contrato |
| --- | --- |
| `POST /api/agents/{profile}/{session}/model-turns/{parent}/delegations` | Envelope estrito de até 16 KiB. Aceita `request_key`, `tool`, `manifest_sha256`, `argument` e `approved: true`. Termina em `202` após gravação durável. Repetição equivalente devolve o recibo com `200` sem novo despacho. |
| `GET /api/agents/{profile}/{session}/model-turns/{parent}/delegations/{id}` | Projeta estado, prazos e resultado confirmado quando disponível. O recibo só pode ser consultado pelo login que concedeu a autorização. |
| `POST /api/agents/{profile}/{session}/model-turns/{parent}/delegations/{id}/cancel` | Solicita cancelamento explícito. Em estado terminal, devolve o estado já confirmado. |

O login ausente ou expirado recebe `401`, perfil fora do escopo recebe
`403` e tentativa de acessar recibo de outro titular recebe `404`.
Repetir a chave com outro pedido recebe `409`. Capacidade esgotada
recebe `429`. O parâmetro `parent` é a chave de requisição do turno
local, resolvida no banco pelo perfil e sessão lógica. O identificador da
operação é único por
`(turno pai, digest do login, request_key)`. Uma representação
canônica versionada em UTF-8, com campos ordenados e chaves únicas,
vincula ferramenta, revisão aprovada e argumento. O digest do login
usa o nonce interno da sessão com domínio específico da delegação.
Os digests só servem à comparação interna. A confirmação HTTP pode ser
repetida se o cliente perder a primeira resposta, sem alterar a fila.

## Execução, cancelamento e recuperação

Os valores abaixo são limites iniciais propostos para validação de
correção. A latência da execução real será medida depois da implementação.

| Limite | Valor de referência |
| --- | --- |
| Profundidade | Um filho por despacho, sem delegação derivada |
| Admissão | Até duas tarefas distintas por turno pai, uma tarefa ativa por perfil e quatro na instalação |
| Execução | Uma reserva ativa na instalação, com escolha por ordem de admissão |
| Prazo | 30 segundos absolutos desde a admissão, com reserva de até 5 segundos por tentativa |
| Retentativa | Até duas tentativas, com espera inicial de 250 ms após falha transitória ou reserva abandonada |
| Saída | Até 8 KiB de JSON canônico e validação pelo schema de saída |

A transação inicial grava `queued` e seu evento. O claim verifica
sessão viva, concessão atual, prazo, vaga, revisão e digest dos
argumentos armazenados. Depois incrementa a geração da reserva e
grava `running`. O worker executa fora da transação. O commit
confere login, revisão, prazo, estado e geração atuais. Grava a
transição, o resultado validado e o evento na mesma transação. A
publicação do conteúdo ocorre depois do commit. A reserva pode expirar
enquanto o cálculo anterior termina, portanto uma função pura pode
rodar outra vez. Só a tentativa vigente pode publicar uma conclusão.

Uma falha transitória pode retornar a `queued` quando ainda há tentativas
e prazo. `succeeded`, `failed`, `cancelled` e `interrupted` são estados
terminais. A validação de entrada e saída, expiração absoluta e mudança
de revisão encerram o trabalho. Cancelamento e conclusão concorrem na
mesma autoridade SQLite. A primeira transição terminal confirmada
prevalece. Uma conclusão tardia é recusada. O fechamento de uma aba
mantém o trabalho somente enquanto a sessão original continuar viva.

O logout, a substituição e a expiração do login invalidam o acesso
imediatamente. A remoção da concessão encerra as tarefas do perfil.
O supervisor cancela a fila correspondente e ignora
saídas atrasadas. A recuperação de um worker usa uma nova geração com
ainda o mesmo login comprovadamente ativo. Após reiniciar o servidor,
as sessões em memória se perderam. Os trabalhos antigos passam a
`interrupted` e exigem outra aprovação a partir de um turno
autorizado pelo novo login.

## Dados duráveis e validação

Separe metadados de tarefa, argumentos ativos, resultados confirmados
e eventos em tabelas ligadas ao recibo. Argumentos saem da fila assim
que a tarefa termina. O resultado fica acessível por até cinco minutos
após o sucesso e somente enquanto o login de origem estiver vivo.
O produtor de eventos registra IDs internos, revisão da ferramenta,
tentativa, instante, estado e motivo fixo. A projeção não inclui token
de sessão, argumentos, digest do pedido, segredos ou resultados.
O recibo interno de deduplicação permanece por até 24 horas. Uma
expiração de payload não reabre a operação. A próxima tentativa
autorizada exige outro pedido, conforme o limite do turno pai.

O backup gerenciado preserva metadados e eventos, descarta argumentos
e resultados e marca tarefas ativas como interrompidas. A verificação
da cópia inclui ausência de payload e integridade. A retenção lógica
do aplicativo não substitui as políticas do host para o banco ativo,
WAL e cópias anteriores.

| Caso | Aceitação |
| --- | --- |
| Autorização | Um login distinto, inclusive do mesmo perfil, fica fora da rota de aprovação, consulta e cancelamento do recibo. |
| Tarefa pura | Schemas fechados rejeitam shells, ferramentas livres, anexos, profundidade e argumentos fora de faixa. |
| Repetição | Dois pedidos equivalentes sob a mesma chave produzem um recibo. Alteração do argumento aprovado gera conflito. |
| Orçamento | Uma disputa entre conexões só concede uma reserva. Uma quinta tarefa global e uma segunda ativa no perfil recebem saturação. |
| Retomada | Expirar uma tentativa mantém o prazo absoluto. Só o novo claim publica e o número de tentativas permanece limitado. |
| Revogação | Cancelamento, troca de login, alteração do catálogo e o instante exato de expiração rejeitam uma saída velha. |
| Armazenamento | Resultado vence, eventos permanecem sanitizados e cópia gerenciada não leva argumentos, saídas ou autorização ativa. |

O modelo executável cobre estas decisões com entradas sintéticas.
A integração com sessões reais, o parsing HTTP, o expurgo de metadados
em 24 horas e a recuperação no produto ficam para os incrementos
seguintes. A janela de deduplicação proposta excede a sessão de 30
minutos do servidor atual.

[Modelo executável](../../tests/test_agent_delegation_contract.py) ·
[Evidência](evidence/profile-agent-delegation-contract.json) ·
[ADR](../decisions/0013-profile-agent-delegation.md)
