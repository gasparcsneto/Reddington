# Lotes e progresso no Studio

O editor permite adicionar **Batch items**, indicar o caminho
da lista em JSON e configurar de 1 a 64 itens por lote. O
salvamento valida o caminho e o tamanho. A primeira publicação
com o nó usa o IR v6 e conserva as revisões anteriores, incluindo
as portas nomeadas de junções IR v5. Condições, esperas e junções
continuam editáveis no mesmo workflow.
[Contrato IR v6](workflow-batch-contract.md) ·
[Editor](../../web/editor.js)

O painel **Batch progress** mostra quantos itens têm checkpoint
confirmado, o total e o estado do cursor. O histórico mostra os
intervalos em numeração a partir de 1. O painel é atualizado pelo
stream autenticado e conserva o último cursor após cancelamento.
A saída final mostra os lotes e a contagem. Um replay usa o
caminho e o tamanho da publicação original.
[Dados do runtime](workflow-batch-engine.md) ·
[Teste de aceitação](../../tests/studio_workflow_batch_smoke.py)

O Chromium local qualificou a edição por teclado, a validação de
parâmetros, o relatório de progresso, o resultado, o cancelamento
e o replay em 1440 × 900 e 390 × 844. Os testes também verificam a
atualização a partir de IR v5, a preservação de tipos numéricos e
o comportamento de navegadores sem suporte a tokens numéricos
exatos. A CI regular verifica a sintaxe do Studio e exercita o
motor por HTTP.
[Evidência](evidence/studio-workflow-batch.json) ·
[Checkpoint](../rades/studio-workflow-batch-state.json)

O recorte cobre divisão em lotes dentro de um passo puro. O
próximo incremento especifica a invocação de subworkflows em
revisão fixa.
