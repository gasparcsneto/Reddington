# Tratamento de falhas no Studio

Abra uma publicação salva e use **Failure handling**. O Studio mostra
a origem, sua revisão e a geração do vínculo. Informe o ID e a revisão
do handler. **Review binding** confere a publicação proposta no
servidor e abre uma confirmação. A gravação compara a geração exibida.
[API e autorização](workflow-failure-handler-api.md)

**Review revocation** mostra a mesma origem e geração antes de revogar.
Handlers já admitidos continuam sujeitos aos próprios controles de
execução. O histórico **Binding audit** apresenta alteração, destino,
operador e data em páginas.

Uma resposta perdida ou um conflito de geração provoca uma única
releitura da situação salva. Com geração diferente, o operador revisa
e confirma novamente. Com geração igual, ele pode confirmar a mesma
solicitação. A interface não repete gravações automaticamente. Trocar
de publicação ou sessão invalida as respostas daquele painel.

**Related runs** identifica a reserva e o estado da entrega.
Quando houver um handler, é possível abrir seu run e voltar à origem.
O próprio run do handler mantém bloqueados o replay e a associação
com efeitos externos. A tela de vínculo e relação usa os metadados
persistidos e o evento de falha sanitizado.

O stream permanece aberto por até 15 segundos por conexão quando
a origem termina com entrega pendente. A checagem nesse estado usa
intervalo de um segundo. Depois da janela, o operador pode reabrir o
registro no histórico para consultar a entrega. A reconexão existente
do Studio tem limite de duas tentativas.

A aceitação Chromium cobriu desktop e smartphone, incluindo conflito
entre duas sessões de operador, perda do pedido e do recibo, revisão
trocada com resposta em voo, logout, destinatário inelegível, revogação
antes e depois da admissão, expiração, auditoria paginada e histórico
reaberto após reinício.
[Contrato e limites](workflow-failure-handler-contract.md) ·
[Evidência](evidence/studio-workflow-failure-handler.json)
