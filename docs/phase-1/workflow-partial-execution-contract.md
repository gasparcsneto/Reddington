# Contrato de execução manual até um nó

A execução parcial fixa uma publicação, um nó de destino e um
objeto JSON de entrada. O planejador reúne a raiz, o destino e
todos os ancestrais necessários. Ele conserva as arestas entre
esses nós, incluindo portas de condição e entradas nomeadas de
junção. A publicação permanece a fonte do grafo e o recorte fica
registrado na execução.
[ADR 0028](../decisions/0028-workflow-partial-execution.md) ·
[Motor e fila](durability.md)

## Admissão e recorte

O operador escolhe uma revisão publicada e um ID de nó nela.
O plano usa os nós alcançáveis na busca reversa desde o destino.
Ele ordena IDs e conexões para serialização e inclui uma versão
do formato de plano. Os limites de 100 nós e 99 arestas se
aplicam ao grafo publicado e, por consequência, ao recorte. Nós fora do recorte aparecem como fora
do plano na visualização. Eles não recebem steps nem entram
na fila.

O primeiro incremento admite operações internas de workflows
puros. Uma chamada de subworkflow dentro do recorte exige um
incremento que qualifique a reserva das execuções filhas. Uma
chamada fora da ancestralidade fica excluída com os demais nós.
Publicações com MCP protegido seguem o fluxo próprio de
aprovação. A admissão de um run parcial é manual, com entrada
explícita adequada ao ensaio.

A chave opcional de idempotência tem o escopo de workflow.
Ela corresponde à revisão, destino, tipo de execução e entrada
JSON tipada do pedido original. Uma chave repetida com parâmetros
diferentes retorna conflito. A transação de admissão grava run,
plano, steps e conexões do recorte, recibo da chave e evento.

## Execução e resultado

Os ancestrais do destino seguem a semântica original das portas.
A condição produz somente o ramo escolhido. Se o ramo do
destino for descartado, a execução concluída indica
`target_state: skipped` e omite a saída do destino. Uma junção
conserva a ordem das entradas e marca quais foram produzidas
ou descartadas. Para sucesso no destino, a saída pública reúne
o checkpoint dele, enquanto o histórico retém os checkpoints
do recorte conforme sua política.

Falha determinística, espera, cancelamento e recuperação seguem
as transições da fila. O replay repete o mesmo plano de execução
e a mesma publicação, com os dados de entrada originais. Ele
grava novos checkpoints próprios. O destino, a revisão e o
recorte disponíveis no histórico permitem verificar o que a
execução efetivamente abrangeu.

A vinculação de efeitos externos admite apenas execuções
integrais elegíveis. O operador usa a execução parcial para
inspecionar o resultado do recorte. Essa separação também se
aplica a runs parciais concluídos com sucesso.
[Contratos de efeitos](durability.md) ·
[Histórico e retenção](workflow-run-retention-contract.md)

## Aceitação

O modelo SQLite verifica seleção de ancestrais, condição com
destino descartado, junção com portas ordenadas, escolha da
raiz, idempotência entre escopos, isolamento da execução e
replay após revisão nova. Ele usa o motor de referência IR v5 de ramificações, esperas e
junções no recorte. A seleção estrutural de um grafo IR v7
qualifica a exclusão de chamadas fora da ancestralidade. O modelo também verifica
rollback da admissão e impede vincular um efeito ao run parcial.

N8-013 registra o teste upstream dos utilitários de execução
parcial e a execução visual de um nó no n8n 3.5.6. O recorte
deste contrato corresponde a uma nova execução Reddington com
entrada explícita, revisão fixa e checkpoints próprios.
[Evidência](evidence/workflow-partial-execution-contract.json) ·
[Matriz](../../audit/feature-parity/matrix.csv)
