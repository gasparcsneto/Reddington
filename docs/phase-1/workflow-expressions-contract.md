# Contrato de expressões puras de workflow

O IR v8 proposto acrescenta um nó `transform`. Ele recebe um
objeto pela porta `main`, calcula campos declarativos e emite o
objeto resultante pela porta `main`. As atribuições usam o mesmo
snapshot de entrada. O valor calculado de um campo só fica
disponível como entrada de um nó seguinte. O grafo, a revisão
fixada e os contratos de IR anteriores preservam sua semântica.
[ADR 0027](../decisions/0027-pure-workflow-expressions.md) ·
[Condições](workflow-conditions-contract.md) ·
[Portas e junções](workflow-join-contract.md)

## Formato e tipos

O nó declara `assignments`, um mapa de 1 a 32 campos de saída.
Cada chave tem de 1 a 64 bytes UTF-8. O avaliador percorre os
campos na ordem de bytes UTF-8 da chave. Ele começa com os
campos da entrada e aplica os resultados depois de avaliar todas
as atribuições. Assim, uma atribuição com falha encerra o passo
sem checkpoint de saída parcial.

| Operação | Campos | Resultado |
|---|---|---|
| `literal` | `value` | Valor JSON literal, incluindo nulo, objeto e lista |
| `input` | `path` | Valor do snapshot de entrada ou marcador interno de ausência |
| `default` | `value`, `fallback` | Avalia o fallback quando o valor está ausente |
| `add` | `left`, `right` | Soma dois inteiros exatos e confere o intervalo da soma |
| `concat` | `left`, `right` | Une duas strings em ordem |
| `equal` | `left`, `right` | Compara dois escalares com seus tipos JSON |
| `if` | `test`, `then`, `otherwise` | Exige teste booleano e avalia um único ramo |

Cada segmento de `path` tem `key` para objetos ou `index` para
listas. A chave é literal, inclusive para pontos, barras e chaves
vazias. O índice começa em zero. O caminho tem de 1 a 16 segmentos,
com até 64 bytes UTF-8 por chave e índices de 0 a 65535.
Chave ou posição inexistente produzem ausência. O acesso com
segmento de tipo incompatível gera erro de tipo.

O operador `default` preserva um `null` explícito. Um resultado
ausente sem fallback é erro. `add` aceita inteiros no intervalo
de `-9007199254740991` a `9007199254740991`. Literais decimais,
exponenciais e `-0` são números de ponto flutuante. A leitura e
a projeção de valores existentes preservam a representação do
motor. `equal` diferencia booleano, inteiro, ponto flutuante,
string e nulo. `concat` exige texto nos dois lados.

```json
{
  "id": "calcular",
  "kind": "transform",
  "assignments": {
    "total": {
      "op": "add",
      "left": {"op": "input", "path": [{"key": "subtotal"}]},
      "right": {"op": "default", "value": {"op": "input", "path": [{"key": "taxa"}]},
                "fallback": {"op": "literal", "value": 0}}
    },
    "primeiro": {"op": "input", "path": [{"key": "itens"}, {"index": 0}]}
  }
}
```

## Limites e execução

O documento valida operadores, campos e tipos de argumentos antes
de publicar. As chaves de configuração e atribuição são únicas. São permitidas até 128 expressões por nó, em até
16 níveis, considerando inclusive os ramos que podem ser ignorados.
A avaliação de um nó tem até 256 operações. Cada expressão
selecionada e cada segmento efetivamente percorrido consomem
uma operação. A configuração do nó, os literais, a entrada, os resultados
intermediários e a saída obedecem ao limite de 64 KiB dos valores JSON. Esses limites
se acrescentam aos limites de grafo, fila e execução já vigentes.

O avaliador opera sobre dados JSON imutáveis com o conjunto de
operadores da tabela. A prévia usa esse mesmo avaliador com um
objeto de amostra escolhido pelo operador. A prévia devolve o
resultado ou um código de erro sanitizado. A persistência da
publicação e a execução continuam operações separadas.

O worker avalia uma publicação fixada e a entrada confirmada de
um predecessor. Uma falha determinística gera códigos
`expression_missing`, `expression_type`, `expression_range`,
`expression_budget` ou `payload_too_large`. A validação estrutural
ocorre antes de executar. O registro operacional usa código,
execução e ID do nó, com os dados da etapa nos campos protegidos
de entrada e saída do run.

O commit do checkpoint obedece à época do lease. Interrupção
antes do commit permite reavaliar a mesma entrada com a mesma
revisão. O commit confirma saída, etapa e evento juntos. Um replay
usa a publicação original. A evolução dos validadores de
subworkflow, portabilidade e retenção passa por testes próprios
ao integrar o IR novo.
[Execução durável](durability.md) ·
[Portabilidade](workflow-portability-contract.md)

## Evidência

O modelo independente compara prévia, execução em SQLite
temporário e replay. Ele cobre tipos, ausência, limites,
short-circuit, isolamento do snapshot, rollback e fencing.
N8-005 contém o resultado anterior das fixtures upstream em
expressões. O Reddington usa uma AST declarativa própria para
o contrato documentado aqui.
[Evidência](evidence/workflow-expressions-contract.json) ·
[Matriz](../../audit/feature-parity/matrix.csv)
