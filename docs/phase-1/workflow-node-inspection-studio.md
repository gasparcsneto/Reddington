# Inspeção de checkpoints por nó no Studio

Em **Run result**, o operador abre **Inspect node checkpoints** e
escolhe um nó da execução exibida. O painel identifica a publicação
fixada, mostra estado e tentativa e lista a proveniência de cada
entrada. Nomes de portas, rotas e decisões de descarte vêm da API.
No recorte parcial a seleção também identifica os nós excluídos da
publicação original.

O painel pede metadados na escolha do nó e um checkpoint por ação
de leitura. A saída indisponível e a entrada descartada ficam sem
ação de leitura. Um checkpoint vazio produzido continua legível.
O decodificador JSON exato do editor preserva as formas numéricas que
vão para a tela. Mudanças de execução, publicação aberta ou sessão
invalidam pedidos em trânsito. A expiração limpa os payloads visíveis
e informa o estado da retenção.

Chromium validou revisão histórica, portas de junção, decimais, recorte
parcial e expiração em 1440×900 e 390×844. O teste HTTP existente
continua cobrindo autorização, escopo, revisão e reinício com SQLite.
O Studio reutiliza o formatador UTC do editor para datas de memória.

[Resultados](evidence/workflow-node-inspection-studio.json) ·
[Checkpoint](../rades/workflow-node-inspection-studio-state.json)
