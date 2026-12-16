# Comparação de revisões no armazenamento

O store Rust consulta o documento de uma revisão publicada explícita
e a geração atual do rascunho do mesmo workflow em uma única leitura
SQLite. A operação exige escopo de operador. Uma geração divergente
retorna conflito, inclusive no pedido de uma página seguinte.

A comparação ordena por categoria, ID de nó e identidade de conexão.
Mudanças de configuração retornam nomes de campos estruturais.
Contagens de conexões preservam duplicidades, rotas nomeadas e
saídas por portas distintas. Portas principais omitidas recebem
o valor implícito do formato. IDs de nó duplicados ou uma conexão
com dois seletores de saída retornam erro de comparação. A página
contém referências e metadados de alteração. Os valores de payload
permanecem no documento de origem.

Os testes Rust no SQLite real verificam a preservação de tipos
numéricos, ordem e paginação após reinício, proteção por papel,
conflito de geração, ambiguidade de identidade e ausência de
valores de configuração no resultado. Este incremento chega ao
armazenamento. A rota autenticada é a próxima tarefa.

[Evidência](evidence/workflow-revision-comparison-store.json) ·
[Checkpoint](../rades/workflow-revision-comparison-store-state.json)
