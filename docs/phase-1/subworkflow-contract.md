# Contrato de subworkflows puros com revisão fixa

O IR v7 proposto acrescenta o nó `call`. A publicação indica
`workflow_id` e o número `revision` da publicação filha. A
execução encaminha o objeto do checkpoint predecessor e recebe
um envelope `{"outputs": {...}}` com as saídas das folhas ativas
do filho, indexadas por ID de nó. O primeiro recorte usa admissão
manual e alvos puros IR v5, v6 ou v7. As execuções IR v1 a v6
mantêm seus contratos anteriores.
[ADR 0024](../decisions/0024-pinned-pure-subworkflows.md) ·
[Contratos do IR v6](workflow-batch-contract.md)

## Publicação e autorização

O `call` recebe e emite pela porta `main`. O ID do alvo e a
revisão positiva exata, até 9.007.199.254.740.991, são parte do
documento aprovado. A publicação exige um alvo existente e
elegível. A travessia das dependências rejeita a repetição de um
ID de workflow no mesmo caminho e limita o aninhamento a
profundidade quatro, com a raiz na profundidade zero. A árvore
completa pode reservar até dezesseis execuções, incluindo a raiz.
O cálculo considera multiplicidade de chamadas e todos os ramos
publicados, inclusive os que possam ser ignorados por condições.

A autorização é a da execução manual de operador local. O motor
admite a filha com o mesmo escopo da raiz e a referência
publicada. Durante essa admissão, a execução filha tem um vínculo
interno e um registro de execução próprios. A interface pode
projetar seus eventos e resultados dentro do escopo autorizado da
raiz. O controle externo de cancelamento e replay usa o ID da
raiz. A execução do filho com outro escopo ou com entradas
externas depende de um contrato de autorização específico.
[Identidade e âmbito](../decisions/0004-runtime-contracts.md)

```json
{
  "schema_version": 7,
  "id": "pai",
  "name": "Executar publicação filha",
  "nodes": [
    {"id": "inicio", "kind": "manual"},
    {"id": "chamar", "kind": "call", "workflow_id": "filho", "revision": 3}
  ],
  "edges": [
    {"from": "inicio", "from_port": "main", "to": "chamar", "to_port": "main"}
  ]
}
```

## Capacidade, identidade e retomada

A admissão da raiz reserva a capacidade da árvore em uma
transação. O total de vagas reservadas por raízes abertas e de
execuções abertas sem reserva compartilha o limite de 128 do
runtime. A filha usa uma vaga já reservada. Assim, mesmo que o
limite esteja ocupado, o pai admitido pode abrir a filha prevista
sem esperar uma vaga adicional. A reserva dura enquanto a raiz
estiver aberta. Workflows sem chamadas usam uma vaga. A escolha
conservadora pode reservar mais vagas do que os ramos ativos
usam. O motor deve aplicar a mesma contagem à admissão manual,
por agenda e por webhook.

Com lease válido, o pai admite a filha, grava o vínculo único
`(parent_run, node)`, registra o ID da filha no evento e passa
para `awaiting_child`, liberando o lease. A filha começa pela
fila comum com o input confirmado e a publicação fixada. Uma
repetição ou um lease antigo não cria outra filha para o mesmo
passo. A retomada reavalia até 32 vínculos terminais por passagem,
em ordem de ID do pai e do nó. Ela confere estado e época do
pai, registra `step.child_resumed` e conclui o passo em uma
transação, sem reivindicar outro lease para a chamada. Os
eventos da chamada carregam identificadores, sem incluir valores
do checkpoint do filho.

Quando a filha conclui, o retorno usa suas saídas confirmadas e
respeita o limite de 64 KiB para o envelope inteiro. O estado
terminal do pai conserva o vínculo e o resultado da filha. Uma
falha terminal de um descendente propaga-se pelos vínculos ativos e
encerra a raiz. Cancelamento e falha terminal da raiz cancelam
descendentes abertos, preservam checkpoints concluídos e liberam
a reserva. O replay cria outra raiz, com entrada e revisão
originais, e usa as mesmas revisões filhas fixadas no documento.

Rollback preserva um único ponto de retomada, tanto na admissão
da filha quanto na confirmação de seu resultado. Reabrir o banco
entre os dois commits recupera o vínculo existente. Duas
conexões podem disputar a retomada, mas somente a transação que
confirma primeiro registra a conclusão local. O primeiro recorte
usa passos puros e a garantia cobre transições no SQLite.

## Verificação e escopo

O modelo SQLite valida publicação, profundidade, recursão,
reserva de capacidade, transferência de objetos, exclusividade,
rollback, reabertura, cancelamento, falha, envelope e replay
fixado. A próxima etapa integra o contrato ao store Rust e à
fila HTTP e verifica migração, supervisão e retomada em processos
separados.
[Modelo executável](../../tests/test_subworkflow_contract.py) ·
[Evidência](evidence/subworkflow-contract.json)

N8-011 registra o teste da Continuidade 002 no n8n 3.5.6,
SHA `e0804bab8702a0a0313b632e4180f3a3cfff4226`. Um workflow pai
chamou um filho e exibiu o valor 314. A reserva conservadora e o
vínculo de revisão descritos aqui são propostas independentes do
Reddington.
[Auditoria experimental](../../audit/n8n/continuity-002/README.md) ·
[Matriz N8-011](../../audit/feature-parity/matrix.csv)
