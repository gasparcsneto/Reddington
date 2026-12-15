# ADR 0024 · Subworkflows puros com revisão fixada

**Estado** · Proposta verificada no modelo SQLite da Continuidade 100.

O IR v7 introduz uma chamada pura para uma publicação filha
existente. A raiz reserva vagas para toda a árvore antes de
entrar na fila. Cada chamada usa uma vaga da mesma reserva,
inclusive quando o teto compartilhado está ocupado. O limite
inicial cobre quatro níveis descendentes e dezesseis execuções
por raiz.

O pai registra a filha e passa para `awaiting_child` na
transação de admissão da chamada. O lease fica livre para outro
trabalho. A reconciliação do resultado usa o vínculo e a época
confirmados, com processamento em lotes limitados. A saída
carrega os resultados das folhas ativas, preservando o limite de
payload. Falha, cancelamento e replay atuam pela raiz da árvore.

O modelo SQLite qualifica o vínculo único, o fencing, a
concorrência, a reabertura e a liberação de capacidade. A etapa
seguinte integra as garantias à fila Rust e às entradas
autorizadas do runtime.
[Contrato e testes](../phase-1/subworkflow-contract.md)
