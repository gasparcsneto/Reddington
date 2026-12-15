# Subworkflows no Studio

O editor permite adicionar **Subworkflow**, escolher um workflow
alvo e fixar a sua revisão. **Review target revision** consulta
essa publicação e mostra seu nome, ID, revisão e versão de IR. A API
confere se o alvo é puro e se a árvore atende os limites de
profundidade e capacidade. Salvar publica uma nova revisão IR v7.
Workflows e revisões anteriores continuam acessíveis.
[Formato e limites](subworkflow-contract.md) · [Editor](../../web/editor.js)

A execução manual do pai mostra os vínculos da filha e os eventos
de admissão, retomada e falha. O painel **Related runs** abre a
execução filha, mostra seu resultado e permite voltar ao pai.
Cancelamento e replay ficam nos controles da raiz. O replay usa
as revisões originais de ambos. Os vínculos apresentados vêm
dos identificadores persistidos pelo motor.
[Motor e histórico](subworkflow-engine.md) ·
[Teste de aceitação](../../tests/studio_subworkflow_smoke.py)

O Chromium local qualificou a seleção e a consulta da revisão,
a navegação por teclado, os controles de execução gerenciada,
replay e cancelamento em 1440 × 900 e 390 × 844. A aceitação
também preservou uma revisão IR v6 ao adicionar a chamada e
verificou a indicação da API em navegador sem suporte a tokens
numéricos exatos. A CI regular valida a sintaxe, o motor e a
execução por HTTP.
[Evidência](evidence/studio-subworkflow.json) ·
[Checkpoint](../rades/studio-subworkflow-state.json)

A próxima etapa especifica formatos independentes de importação
e exportação para workflows e suas referências fixadas.
