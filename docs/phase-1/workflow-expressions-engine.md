# Expressões puras no motor Rust

O IR v8 admite o nó `transform` pela API. O Rust valida a AST,
os campos de destino e os limites de trabalho. O worker usa o
snapshot de entrada da etapa, calcula as atribuições e confirma
a saída pelo checkpoint existente. A coluna `ir_version` do
SQLite v29 identifica a revisão do workflow.
[Contrato](workflow-expressions-contract.md) ·
[ADR 0027](../decisions/0027-pure-workflow-expressions.md)

## Prévia autenticada

Um operador pode enviar uma amostra para
`POST /api/workflow-expressions/preview`. O corpo recebe
`assignments` e `input`. O endpoint valida a AST e chama
o mesmo avaliador do worker. Em caso de sucesso, responde
`200` com `output`. Uma falha de avaliação responde
`422` com o código da expressão. Uma publicação e sua
execução seguem os endpoints de workflow e de runs.

```json
{
  "assignments": {
    "total": {
      "op": "add",
      "left": {"op": "input", "path": [{"key": "subtotal"}]},
      "right": {"op": "literal", "value": 3}
    }
  },
  "input": {"subtotal": 2}
}
```

A resposta contém `{"output":{"subtotal":2,"total":5}}`.
A execução manual persiste o mesmo resultado para a mesma
entrada. Replay recupera a publicação original, inclusive
quando outra revisão já está disponível.

## Integração e aceitação

O grafo IR v8 combina transformação, espera, lotes, junções,
condições e chamadas fixadas. Cada chamada exige a revisão
compatível com o IR do pai. O pacote versionado exporta e
importa publicações puras v8 com as referências remapeadas.
Histórico e retenção usam a mesma estrutura dos runs puros
e a política confirmada de retenção.
[Portabilidade](workflow-portability-engine.md) ·
[Retenção](workflow-run-retention-api.md)

Os testes verificam combustível, tipos, saída limitada,
rollback, execução sob lease e replay. O teste HTTP compara
a saída da prévia autenticada à do worker sobre a mesma entrada
e repete o run depois de reiniciar o servidor. A configuração
visual de expressões é o próximo incremento.
[Evidência](evidence/workflow-expressions-engine.json)
