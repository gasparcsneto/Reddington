# ADR 0031 · Leitura de entradas e saídas de um step

**Estado** · Validada no modelo e na API local do armazenamento Rust.

A consulta fixa run, revisão e nó. O passo inicial lê metadados
da fila e do plano materializado. O operador pode pedir um único
payload por vez. A origem de uma entrada identifica o nó predecessor
e a porta fixa ou nominal. A decisão de descarte acompanha a porta.
A saída é o checkpoint já gravado do step selecionado.

Persistir uma segunda cópia de cada objeto duplicaria espaço e
aplicação de retenção. Reexecutar para reconstruir entradas perderia
a relação com a tentativa original e com a revisão. As bordas
duráveis, snapshots e checkpoints existentes dão uma leitura
somente de consulta. A compatibilidade com revisões antigas usa
os dados fixados na fila e o código de descarte registrado.

A autorização de operador e as verificações de expiração correm
antes da leitura do JSON. O recorte exclui publicações MCP protegidas.
O limite de um payload por resposta limita o maior caso de uma junção
de oito entradas.
[Contrato e aceitação](../phase-1/workflow-node-inspection-contract.md) ·
[API e evidência](../phase-1/workflow-node-inspection-api.md)
