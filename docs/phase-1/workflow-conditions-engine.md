# Condições no motor Rust

A publicação e a admissão manual HTTP aceitam o IR v3 para workflows
puros. Cada condição aplica um predicado tipado e escolhe a saída
`true` ou `false`. A validação da revisão exige uma porta de origem
válida para cada aresta do IR v3. A admissão fixa a revisão e a entrada.
Os caminhos de agendamento e webhook continuam qualificados para IR v1.
O Studio oferece edição do IR v3 em navegadores que preservam
tokens numéricos do JSON. [Configuração e limites do Studio](studio-workflow-conditions.md)
[Contrato IR v3](workflow-conditions-contract.md) ·
[Validador](../../src/model.rs)

## Execução e migração

O SQLite v22 acrescenta às etapas a porta escolhida e a condição que
causou um descarte. O feed de eventos registra `step.branch_selected`
com `branch` e `step.skipped` com `decision`. Campos opcionais ficam
ausentes das respostas quando sem valor. O worker continua usando a
fila existente. Ao finalizar a condição, o store revalida o lease e
lê o predicado e o checkpoint da publicação fixada. A escrita da saída,
da decisão, dos descartes, dos passos disponíveis e dos eventos ocorre
na mesma transação.

Passos ignorados têm zero tentativas. O run termina em sucesso quando
os passos restantes estão concluídos ou ignorados. O resultado inclui
as folhas executadas. Quando a porta escolhida estiver sem conexão, a
condição fornece a saída daquela folha. Os testes migram um banco v21
com execuções IR v1 e v2, preservando o resultado concluído v1 e o nó
MCP em espera da autoridade de aprovação.
[Persistência da execução](../../src/sqlite.rs) ·
[Decisões condicionais](../../src/workflow_conditions.rs)

## Verificação numérica

Os testes enviam JSON bruto por HTTP, persistem as admissões, reiniciam
o servidor e executam os casos com um worker independente. Incluem
`1`, `1.0`, `1e0`, os limites ±9007199254740991, valores adjacentes,
booleanos, nulo e campo ausente. O zero negativo `-0` mantém a
representação de ponto flutuante do parser usado pelo runtime. O
contrato de tipos distingue esse valor de `0` inteiro.

A decodificação JSON usa o modo `float_roundtrip` do `serde_json`. O
teste revelou que o modo padrão podia converter `9007199254740991.0`
em `9007199254740990.0` durante a leitura. O modo adotado preserva o
valor de ponto flutuante e mantém sua distinção em relação ao inteiro.
A validação rejeita literais decimais ou exponenciais em predicados de
inteiro. O replay carrega novamente a entrada salva e a revisão do run
original, preservando a decisão.

Cinco testes Rust exercitam migração, rollback, fencing de lease,
retomada, replay, passos ignorados, folhas sem conexão e recusa de IR v3
no agendamento e webhook. O teste de processo cobre 20 casos
por HTTP e três replays. A validação local do Studio inclui um navegador
sem suporte às operações de JSON necessárias para editar IR v3.
[Testes Rust](../../tests/durable/workflow_conditions.rs) ·
[Teste de processo](../../tests/workflow_conditions_smoke.py) ·
[Evidência](evidence/workflow-conditions-engine.json) ·
[Checkpoint](../rades/workflow-conditions-engine-state.json)
