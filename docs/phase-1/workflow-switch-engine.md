# Motor de rotas nomeadas no Rust

O worker usa os predicados existentes para escolher a primeira regra
do Switch que corresponde ao objeto de entrada. A fila relê a revisão
e o checkpoint precursor dentro da conclusão com fencing. A saída
conserva o JSON de entrada. A mesma transação grava `chosen_route`,
o evento `step.route_selected` e a disposição das conexões.
[Contrato e exemplos](workflow-switch-contract.md)

A migração SQLite v31 acrescenta colunas opcionais em steps, eventos
e entradas de workflow. As portas binárias e campos históricos
mantêm seus formatos. As novas entradas resolvem a porta nominal
quando definida e preservam a porta fixa das entradas legadas.
Quando a porta escolhida estiver sem conexão, a saída do Switch
aparece como folha da execução integral.

A API de operador aceita a publicação IR v9 e informa a porta
selecionada nos detalhes e eventos. O plano parcial conserva
`from_route` e o histórico distingue um destino descartado e
uma saída produzida. A rota escolhida permanece reproduzível
após reinício e depois de publicar uma ordem diferente. O
pacote de publicações mantém as rotas do Switch, inclusive
quando carregado como subworkflow fixado em uma revisão.

O IR v9 mantém composição com condição binária, espera, lotes,
transformações e a política de retenção. O teste de migração
qualifica um banco v30 com um run parcial legado. Um evento
artificialmente rejeitado força rollback do checkpoint e das
entradas. Um segundo worker recupera o step depois de expirar
o lease. Os testes de aceitação não executam efeitos externos.
A edição de Switch no Studio é o próximo incremento.
[Evidência](evidence/workflow-switch-engine.json) ·
[Matriz](../../audit/feature-parity/matrix.csv)
