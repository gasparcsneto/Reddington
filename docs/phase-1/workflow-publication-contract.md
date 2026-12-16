# Rascunho e publicação de workflows

O endpoint atual `POST /api/workflows` publica uma revisão imutável após
validar o documento e a revisão esperada. Runs, inspeção, agendamentos,
webhooks e subworkflows resolvem revisões por identificadores persistidos.
A nova superfície preserva essa compatibilidade e oferece salvamento
explícito de rascunho no Studio entre publicações.

## Modelo proposto

Cada workflow admite um rascunho editável. Um workflow novo pode ter
rascunho antes de receber a revisão 1. A tabela de rascunhos guarda
identificador, geração monotônica, revisão-base opcional, documento
limitado por bytes, instante e ator que editou. A geração de rascunho
é independente da sequência de revisões públicas. A enumeração de
publicações mantém seu contrato, inclusive quando existem apenas rascunhos.

O save de rascunho exige geração esperada e revisão-base declarada.
Operações concorrentes seguem compare-and-swap. Uma geração antiga
recebe conflito. Uma publicação por outro operador ou pela API atual
torna o rascunho baseado na revisão anterior desatualizado. O Studio
pode abrir e comparar as versões e enviar outro save explícito com a
nova base. O servidor verifica a base indicada e a geração corrente.

## Publicação

O operador solicita publicação da geração de rascunho que revisou,
incluindo a revisão pública esperada. O servidor resolve essas duas
precondições em transação SQLite imediata. Aplica as validações atuais
de grafo, versão, dependências e autoridade. Em uma única transação,
grava a revisão, avança o ponteiro público e associa a geração publicada
à revisão resultante. Consultas existentes continuam a ler apenas da
tabela de publicações. A atualização de ponteiro alcança clientes que
explicitamente usam a revisão mais recente. Vínculos fixados continuam
a usar seus identificadores originais.

A repetição da mesma solicitação confirma a associação histórica entre
a geração e a revisão atribuída. Uma resposta perdida pode ser recuperada
mesmo que outra publicação tenha avançado o ponteiro. A associação exige
o mesmo workflow, geração e revisão-base. Uma nova geração precisa de
nova ação. Validação rejeitada ou interrupção antes de commit não grava
recibo nem avança o ponteiro público.

Um rascunho incompleto pode ser salvo sob limites de formato e tamanho.
Execução, agendamento, webhook, subworkflow, importação publicada e
efeitos executáveis têm como alvo revisões públicas. A revisão conserva
o documento publicado e seu IR originais. Rascunhos e seus recibos são
restritos ao escopo de operador. A autorização existente continua
obrigatória para publicações com MCP ou efeitos. O save de rascunho
não cria eventos de execução nem autoriza recursos do workflow.

## Ordem de implementação

1. Acrescentar tabelas de rascunho e associação com migração e leitura
   dos bancos existentes. Preservar a sequência pública.
2. Expor leitura, save por geração e operação de publicação por rascunho.
   Reusar a validação e as políticas da publicação atual.
3. No Studio, mostrar separadamente geração salva e revisão publicada,
   explicitar a publicação e exibir conflitos antes de reenviar.
4. Testar persistência, concorrência com a API atual, compatibilidade de
   vínculos, integração HTTP, navegação por teclado e viewport de telefone.

O modelo executável do contrato usa SQLite descartável. Os limites do
grafo Rust e os controles HTTP permanecem requisitos da implementação.

[Resultados](evidence/workflow-publication-contract.json) ·
[Checkpoint](../rades/workflow-publication-contract-state.json)
