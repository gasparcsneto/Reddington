# ADR 0027 · Expressões tipadas e limitadas para workflows

**Estado** · Validada no modelo SQLite, no motor Rust, na prévia HTTP e no Studio.

O IR v8 acrescenta um nó de transformação declarativo. O nó
lê uma entrada imutável, aplica operações definidas em uma AST
JSON e confirma seu objeto de saída pelo caminho durável
existente. A prévia e o runtime compartilham o avaliador para
que tipos, falhas e limites tenham o mesmo significado.

A AST usa uma união por operador. Seleção de campos e listas,
fallback de ausência, soma de inteiros exatos, concatenação,
igualdade escalar e seleção booleana compõem o primeiro recorte.
Um orçamento por nó limita o trabalho de cada uso da AST. O
editor pode editar e consultar expressões a partir da mesma
representação de publicação.

A AST mantém o formato serializável e a revisão fixada. Um
avaliador de linguagem de propósito geral exigiria um runtime
e isolamento adicionais. A incorporação de uma DSL textual
exigiria parser e regras de precedência. A AST oferece o
contrato de dados do editor visual e mantém aberta a adoção de
uma sintaxe posterior.
[Contrato e aceitação](../phase-1/workflow-expressions-contract.md)
[Motor Rust e API de prévia](../phase-1/workflow-expressions-engine.md)
[Edição e aceitação visual](../phase-1/studio-workflow-expressions.md)
