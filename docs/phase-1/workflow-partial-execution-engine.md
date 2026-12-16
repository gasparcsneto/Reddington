# Execução parcial na fila Rust

A API autenticada admite um run até um nó de uma revisão
publicada. O SQLite v30 grava a projeção, o destino e os steps
dos ancestrais na mesma transação de admissão. O mesmo caminho
da fila aplica leases, condições, junções, espera e checkpoints.
[Contrato](workflow-partial-execution-contract.md) ·
[ADR 0028](../decisions/0028-workflow-partial-execution.md)

## Entrada do operador

Envie `POST /api/workflows/{id}/partial-runs` com `revision`,
`target`, `input` e, opcionalmente, `idempotency_key`.
Uma admissão nova retorna `202`. A repetição exata de uma
chave retorna `200` e o mesmo ID de run. Reutilizar a chave
com destino, modo, revisão ou entrada diferente gera conflito.

A resposta de `GET /api/runs/{id}` inclui `partial.plan` e
`partial.target_state` para execuções parciais. O plano
lista os membros e as conexões escolhidas. Um destino descartado
tem estado `skipped`. Em sucesso, a saída do run contém o
checkpoint do destino. O histórico indica o destino pelo
campo `partial_target`.

O recorte permite operações internas de publicações puras.
A admissão exclui recortes com chamadas de subworkflow na
ancestralidade. A vinculação de efeitos recebe uma execução
integral elegível. O replay da execução parcial conserva seu
plano e a revisão original dentro da mesma fronteira.

## Aceitação

Os testes Rust cobrem publicações existentes, idempotência,
rollback, duas admissões concorrentes, junção após espera,
alvo descartado, ausência de steps fora do recorte e migração
do esquema v29. O teste HTTP executa a revisão fixada, verifica
o vínculo de efeitos apenas em execução integral e refaz a
execução parcial após atualizar a publicação e reiniciar o
servidor. As ações no editor serão disponibilizadas no próximo
incremento.
[Evidência](evidence/workflow-partial-execution-engine.json)
