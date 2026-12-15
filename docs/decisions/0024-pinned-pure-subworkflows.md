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

A Continuidade 101 integra o IR v7 e as reservas de árvore ao
SQLite v26. A fila Rust concilia resultados presos a revisões
fixas e reaproveita a mesma contagem de capacidade nas admissões
manual, por agenda e por webhook. O teste HTTP preservou a filha
quando o servidor reiniciou antes de confirmar a saída do pai.
[Motor e evidência](../phase-1/subworkflow-engine.md)

A Continuidade 102 expõe a configuração da revisão filha no Studio
e a navegação entre os runs relacionados. Os testes de Chromium
qualificam teclado, publicação, replay e cancelamento no desktop
e no smartphone.
[Studio e aceitação](../phase-1/studio-subworkflow.md)
