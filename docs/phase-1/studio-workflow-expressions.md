# Expressões de workflow no Studio

O nó **Transform** do editor cria uma publicação IR v8. No
inspetor, o construtor **Add an assignment** compõe atribuições
de leitura, literal, valor padrão, soma, concatenação e
igualdade. A área **Assignments (JSON)** recebe a AST completa,
incluindo expressões condicionais. O editor identifica chaves
duplicadas antes da publicação.
[Contrato da AST](workflow-expressions-contract.md) ·
[Motor Rust](workflow-expressions-engine.md)

O operador autenticado usa **Preview with run input** para
avaliar a expressão com o JSON de entrada atual. O Studio usa
a resposta do avaliador Rust, inclusive os tipos numéricos e
os códigos de erro. Alterar a expressão ou a entrada limpa a
prévia anterior. Salvar e executar são ações separadas.

O fluxo de testes abre uma publicação IR v8, executa a
transformação visual com ponto flutuante e um inteiro grande,
acrescenta uma chamada e salva a próxima revisão fixada. A
prévia e o checkpoint retornam o mesmo objeto. O Chromium foi
validado em desktop e smartphone.
[Evidência](evidence/studio-workflow-expressions.json)
