# ADR 0021 · Espera UTC durável em workflows puros

**Estado** · Implementada e testada no motor Rust na Continuidade 092.

O IR v4 acrescenta duração relativa fixa a um nó puro. O
armamento sob lease confirma um prazo absoluto UTC e leva o passo a
`sleeping`. O run conserva sua vaga de execução aberta, enquanto o
worker fica livre para outro trabalho. O limite da espera no primeiro
recorte é de um dia por nó.

A própria fila examina até 32 prazos vencidos por passagem e decide a
retomada por estado, época e identidade persistidos. A mesma
transação confirma a saída pass-through, registra a retomada e libera
os filhos. O cancelamento e a falha terminal encerram timers pendentes.
O replay usa a publicação original e calcula um prazo novo a partir
do armamento do novo run.

O relógio UTC e o SQLite permitem reabrir a fila com os mesmos prazos.
A retomada do timer dispensa tarefas permanentes por workflow e usa as
regras de capacidade do runtime local. Publicações IR v1 a IR v3
mantêm suas semânticas existentes.
[Implementação](../phase-1/workflow-wait-engine.md) ·
[Especificação e testes](../phase-1/workflow-wait-contract.md) ·
[Condições e checkpoints](0020-pure-workflow-conditions.md)
