# Contrato de condições para workflows puros

O IR v3 acrescenta a condição binária `condition` aos nós
`manual` e `set`. Uma condição avalia um predicado declarativo sobre
o objeto recebido e encaminha o mesmo objeto pelo ramo escolhido.
O nó usa apenas a entrada, a publicação fixada e operações puras.
As revisões IR v1 continuam com o formato e a semântica de `Manual`,
`Set` e fan-out existentes. O IR v2 conserva o contrato específico
para MCP.
[Contrato do núcleo](core-spec.md) ·
[Validador existente](../../src/model.rs) ·
[ADR 0020](../decisions/0020-pure-workflow-conditions.md)

## Grafo e formato

O IR v3 é uma árvore dirigida a partir de uma única raiz `manual`.
Cada nó posterior tem um predecessor e uma entrada implícita `main`.
Cada aresta informa `from`, `to` e `from_port`. Nós `manual` e `set`
têm saída `main`. `condition` tem saídas `true` e `false`, com zero
ou mais filhos em cada uma. O motor copia a saída a todos os filhos
da porta escolhida. Um ramo escolhido sem arestas encerra o caminho
na própria condição. A publicação rejeita portas inválidas,
predecessores duplicados, ligações para a raiz, nós inalcançáveis e
ciclos. A posição visual segue opcional. O teto do grafo permanece em
100 nós e 99 arestas. O objeto de entrada ou saída continua limitado a
64 KiB no formato usado pelo motor.

```json
{
  "schema_version": 3,
  "id": "triagem",
  "name": "Triagem local",
  "nodes": [
    {"id":"inicio","kind":"manual"},
    {"id":"decidir","kind":"condition","predicate":{"path":["evento","prioridade"],"op":"gt","value":5}},
    {"id":"revisar","kind":"set","fields":{"destino":"revisao"}},
    {"id":"arquivar","kind":"set","fields":{"destino":"arquivo"}}
  ],
  "edges": [
    {"from":"inicio","from_port":"main","to":"decidir"},
    {"from":"decidir","from_port":"true","to":"revisar"},
    {"from":"decidir","from_port":"false","to":"arquivar"}
  ]
}
```

## Predicados e tipos

`path` contém de 1 a 16 chaves literais de objetos JSON, com até 64
bytes UTF-8 por chave. Uma chave vazia é permitida. Pontos e barras
são tratados como caracteres da chave. A busca percorre objetos,
encerrando com valor ausente se um segmento faltar ou se o valor
intermediário tiver outro tipo. O resultado da comparação sempre
seleciona exatamente uma porta.

| Operador | Configuração e resultado `true` |
| --- | --- |
| `exists` | Recebe `path`. O campo existe, inclusive quando seu valor é `null`, um objeto ou uma lista. |
| `eq` | Recebe literal `null`, booleano, inteiro exato ou texto de até 256 bytes. Os tipos e valores do campo e do literal coincidem. |
| `gt` | Recebe literal inteiro exato. O campo é um inteiro exato estritamente maior. |
| `lt` | Recebe literal inteiro exato. O campo é um inteiro exato estritamente menor. |

Inteiros exatos têm magnitude até `9007199254740991`, o intervalo
representável no editor e no motor. Números com parte decimal, expoente ou zero com sinal negativo são
valores de ponto flutuante no runtime. [Qualificação numérica](workflow-conditions-engine.md) Booleanos
e strings têm tipos próprios. A comparação de texto usa os caracteres
exatos, independentemente de locale. Tipo incompatível, valor ausente
ou número fora do intervalo seleciona `false`, salvo a regra de
presença de `exists`. Um documento com operador, caminho ou literal
inválidos é rejeitado na publicação. O contrato abrange uma condição
binária por nó. Composição de regras, avaliação de expressões,
multisseleção, junção de predecessores e loops seguem como extensões.

## Admissão, decisão e persistência

A execução fixa a publicação e a entrada antes de criar os passos.
A raiz começa pronta e os demais passos aguardam a decisão do
predecessor. O worker reivindica por horário de disponibilidade,
ID da execução e ID de nó. A ordem de declaração das listas de nós
e arestas não determina o ramo nem o resultado. Eventos de trabalhos
independentes podem intercalar conforme a ordem de seus commits.

A mesma transação confirma a condição com `succeeded`, sua saída e
porta escolhida, o evento `step.branch_selected`, a liberação dos
filhos da porta escolhida e a marcação dos descendentes da outra
porta como `skipped`. Cada passo ignorado tem uma referência ao nó
que tomou a decisão e um evento `step.skipped`. Dentro do commit,
os eventos de descarte são gravados em ordem de ID do nó. Esses
passos têm zero tentativas e não geram saída. A trilha grava o ramo
e seus identificadores, mantendo o conteúdo usado pelo predicado na
entrada e no checkpoint privado da execução.

A execução chega a `succeeded` quando todos os passos estão
`succeeded` ou `skipped`. O resultado mapeia por ID as folhas
executadas com sucesso. Se a porta escolhida da condição estiver sem
filhos, a própria condição fornece a saída daquela folha. Um erro
terminal preserva os passos já concluídos ou ignorados, torna a
falha `dead_letter` e cancela o trabalho pendente. O contrato do IR v1
continua a produzir as saídas das folhas de seu fan-out.

## Retry, recuperação e replay

A decisão só se torna observável após o commit. Uma falha de escrita
reverte saída, porta, habilitação de filhos, descartes e eventos.
O retry usa o mesmo orçamento e espera da fila existente. Antes do
commit, a expiração do lease permite que outro worker reavalie a mesma
entrada fixada. O lease atual e sua época controlam o commit. O limite
de tentativas pode encerrar o nó sem ramo escolhido. Após confirmar a
porta, a reabertura do SQLite recupera os checkpoints e prossegue
somente com os descendentes habilitados.

O replay cria outro run a partir de uma execução terminal e usa a
publicação e a entrada originais. A execução replayada registra sua
própria decisão. A edição do workflow depois da execução original
produz outra publicação e só afeta futuras admissões que escolham essa
revisão.
[Contratos de runtime](../decisions/0004-runtime-contracts.md) ·
[Rotas atuais de execução](../../src/sqlite.rs)

## Evidência e recorte

O modelo usa SQLite real e confirma tipagem, portas, validação do
grafo, ramificação aninhada, fan-out, ramo sem conexão, transação,
retry, esgotamento de leases, retomada, replay e leitura de runs v1.
O executor Rust foi qualificado para admissão manual com SQLite v22,
revisão fixada, migração de execuções existentes e verificação numérica
por HTTP. [Motor Rust](workflow-conditions-engine.md) Agenda e webhook
local mantêm sua elegibilidade para IR v1 até qualificação específica.

A auditoria N8-015 observou dois itens encaminhados acima do limiar e
um abaixo na Continuidade 002, com n8n 3.5.6 e referência no SHA
`e0804bab8702a0a0313b632e4180f3a3cfff4226`. A evidência pertence ao
recorte de condição binária. O modelo local foi escrito como
implementação independente e usa um objeto por entrada de nó.
[Auditoria de referência](../../audit/n8n/continuity-002/README.md) ·
[Modelo SQLite](../../tests/test_workflow_conditions_contract.py) ·
[Evidência](evidence/workflow-conditions-contract.json)
