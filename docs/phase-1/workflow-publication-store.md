# Persistência de rascunhos e publicação

A migração SQLite 33 acrescenta o rascunho de um workflow e as
associações entre gerações de rascunhos e revisões publicadas. A base
existente mantém suas revisões. O catálogo de execução continua a
resolver apenas publicações. Um rascunho pode guardar um grafo
incompleto para edição e pode existir antes da primeira publicação.

A gravação exige operador, geração esperada e revisão-base pública.
Uma edição concorrente com a mesma geração tem um vencedor. Quando
a publicação direta avança a revisão-base, o save seguinte exige a
base atual. A publicação do rascunho reutiliza a validação manual
existente e a gravação de uma nova revisão. O ponteiro público, a
revisão imutável e o recibo são escritos na mesma transação. A
repetição da mesma geração e base recupera a revisão atribuída mesmo
depois de uma publicação posterior.

Seis testes do store real verificam autorização e catálogo, concorrência
de edição e publicação, migração da versão 32, reinício, repetição e
rollback quando o recibo falha. Este incremento termina no store Rust.
A API de operador e os controles de edição serão incrementos
independentes.

[Evidência](evidence/workflow-publication-store.json) ·
[Checkpoint](../rades/workflow-publication-store-state.json)
