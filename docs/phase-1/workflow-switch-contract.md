# Contrato de seleção entre rotas nomeadas

O IR v9 acrescenta o nó puro `switch`. Ele recebe um objeto JSON pela
porta `main`, avalia de uma a oito regras na ordem publicada e escolhe
a porta da primeira regra verdadeira. Se nenhuma regra corresponder,
escolhe a porta de fallback. A saída conserva o objeto de entrada e os
tipos de seus valores.
[ADR 0029](../decisions/0029-pure-workflow-switch.md)

```json
{
  "id": "classify",
  "kind": "switch",
  "routes": [
    {"port": "critical", "predicate": {"op": "gt", "path": ["score"], "value": 90}},
    {"port": "review", "predicate": {"op": "gt", "path": ["score"], "value": 60}}
  ],
  "fallback_port": "routine"
}
```

Um objeto com `score: 95` segue pela porta `critical`, embora também
satisfaça a segunda regra. Uma conexão declara a rota pela qual recebe
a saída, por exemplo
`{"from":"classify","from_route":"review","to":"queue","to_port":"main"}`.
`from_port` continua a representar as portas fixas dos demais nós.
Uma conexão do Switch usa somente `from_route`. Rota de outro nó,
nome ausente ou não declarado e presença simultânea das duas
representações impedem a publicação.

As portas do Switch são IDs ASCII com distinção entre maiúsculas e
minúsculas. Os nomes `main`, `true` e `false` ficam reservados
para as portas fixas. Regras e fallback usam nomes distintos. As
regras usam os [predicados tipados](workflow-conditions-contract.md),
inclusive suas semânticas de valor ausente, nulo, booleano e inteiro.
A comparação de ordem aceita apenas inteiros exatos. A ausência de
um caminho pode produzir fallback. Alterar a ordem exige nova
publicação.

## Fila, junções e recuperação

A transação de conclusão verifica o lease e grava saída, rota escolhida,
evento `step.route_selected` e disposição das conexões derivadas. A
rota escolhida pode alimentar vários destinos. As entradas das demais
rotas tornam-se descartadas. A junção aguarda a definição de todas as
entradas e mantém a ordem e o estado de cada porta. Descendentes sem
entrada produzida ficam descartados segundo a regra de proveniência
do motor. Quando a rota escolhida não tem conexão ativa, a saída do
Switch é uma saída folha na execução integral.

O histórico do step pode expor `chosen_route` e o evento expõe `route`.
Ambos contêm apenas o identificador da rota. As portas fixas e o campo
`chosen_port` preservam o contrato das condições binárias. A migração
pode acrescentar campos opcionais às tabelas existentes e conservar os
checks das portas fixas. Para uma entrada persistida, a resolução
prioriza a rota nominal quando presente e mantém a porta fixa nas
linhas legadas. A decisão não sobrevive a um rollback isoladamente
e um lease expirado não pode gravá-la depois da recuperação.

A execução parcial preserva `from_route` nas arestas do plano. O
Switch calcula a mesma rota que calcularia na execução integral.
Se a rota escolhida estiver fora da ancestralidade fixada do destino,
o destino fica descartado sem saída. O replay usa a publicação e o
plano originais. Publicar uma ordem diferente depois do primeiro run
não altera sua escolha em replay.

## Aceitação e limites

O modelo em SQLite temporário cobre primeiro acerto, fallback,
ordenação, fanout, junção, valor JSON tipado, destino descartado,
replay fixado, recuperação de lease e rollback da gravação do evento.
Os testes do motor devem adicionalmente qualificar migração de dados
legados, inspeção por HTTP, bundles, chamadas fixadas e retenção.
A implementação permanece declarativa e pura, com os limites
existentes de grafo e de payload.

N8-015 registra a observação de ramificação binária no laboratório
C2-UI e a inspeção da referência ao Switch. A execução experimental
do Switch upstream e suas opções de edição continuam sem verificação
neste recorte. O contrato, os exemplos e a implementação de referência
são próprios do Reddington.
[Experimento C2-UI](../../audit/n8n/continuity-002/README.md#c2-ui--canvas) ·
[Evidência](evidence/workflow-switch-contract.json) ·
[Matriz](../../audit/feature-parity/matrix.csv)
