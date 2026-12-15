# Junção de ramos no Studio

O editor permite adicionar **Join branches** e configurar de duas
a oito entradas. Cada entrada tem um nome e uma origem explícita.
O seletor de origem mostra as portas `true` e `false` de condições
e a porta `main` dos outros nós. No canvas, as conexões terminam na
porta de destino que consta na publicação. Os controles permitem
renomear, ordenar, adicionar e remover portas. A ordem publicada
define a ordem dos valores no resultado.
[Formato e semântica do IR v5](workflow-join-contract.md) ·
[Editor](../../web/editor.js)

Ao adicionar a primeira junção, o próximo salvamento publica
uma revisão IR v5. O editor completa os nomes de portas das
arestas existentes na nova revisão. As revisões publicadas
anteriormente continuam acessíveis. As opções de origem excluem
o próprio nó e seus descendentes. O salvamento indica entradas
desconectadas e exige nomes distintos no formato aceito. A API
valida novamente o grafo. Navegadores sem preservação de tokens
numéricos recebem a orientação de usar a API.
[Motor e publicação](workflow-join-engine.md)

A execução manual usa a revisão selecionada. O histórico mostra
`step.join_ready` e o resultado da junção, inclusive os objetos
produzidos e as portas ignoradas. O replay retém os nomes, a ordem
e as conexões da publicação original.
[Teste de aceitação](../../tests/studio_workflow_join_smoke.py)

A validação local em Chromium 156.0.8078.79 cobriu teclado, portas
nomeadas, validação, publicação, execução, histórico e replay em
1440 × 900 e 390 × 844. Os testes de regressão exercitam os
editores de condição e espera. A CI regular cobre a sintaxe do
Studio, o motor e os testes de processo HTTP.
[Evidência](evidence/studio-workflow-join.json) ·
[Checkpoint](../rades/studio-workflow-join-state.json)

A qualificação cobre a junção pura com execução manual. O próximo
incremento especifica o processamento de lotes limitados, com
cursor durável e retomada.
