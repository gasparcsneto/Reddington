# Restauração de uma revisão como rascunho

Um operador confirma a cópia de uma revisão histórica publicada para
uma nova geração de rascunho do mesmo workflow. A confirmação fixa a
revisão de origem, a revisão pública atual esperada, a geração de
rascunho esperada e a chave da solicitação. A geração esperada pode
ser nula quando ainda não existe rascunho. IDs e chaves seguem o formato
aceito pelo workflow, e os números de revisões e de gerações são positivos. A revisão-base do rascunho
restaurado é a publicação atual que foi confirmada pelo operador.
A restauração preserva a revisão publicada, seus runs e seu histórico.

## Pré-condições e atomicidade

A operação revalida a sessão autorizada na fronteira do store. A
transação SQLite verifica o workflow, a existência
da revisão de origem e as precondições de publicação e geração.
A cópia usa os limites e o formato do armazenamento de rascunhos.
A restauração do editor comum exige que a origem e a publicação
corrente sejam elegíveis para o fluxo manual. As publicações protegidas
por MCP seguem sua política existente.

A gravação da nova geração e do recibo ocorre na mesma transação. Se
uma das duas operações falhar, ambas são revertidas. Duas confirmações
concorrentes com a mesma geração de partida podem mudar o rascunho
uma vez. A confirmação perdedora retorna conflito.

## Recibo e resposta perdida

A chave da solicitação pertence ao workflow. O recibo associa a chave
ao operador, à revisão de origem, à base e à geração esperadas e à
geração produzida. O mesmo operador, em uma sessão válida, pode
repetir a confirmação exata e recuperar o recibo sem criar outra
geração, inclusive após reinício e depois de novas gravações.
Uma chave repetida com seletores ou operador diferentes retorna
conflito. O recibo contém metadados. Abrir o rascunho atual é uma
consulta separada.

O modelo de referência usa SQLite e workflows sintéticos. Ele verifica
o isolamento da publicação, os conflitos de geração, proteção de
publicações e operador, recuperação de recibo após alterações
posteriores e atomicidade da gravação.

[Evidência](evidence/workflow-revision-restore-contract.json) ·
[Checkpoint](../rades/workflow-revision-restore-contract-state.json)
