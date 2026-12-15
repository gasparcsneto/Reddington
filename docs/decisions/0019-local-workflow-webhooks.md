# ADR 0019 · Webhook local e autenticado para workflows puros

**Estado** · Proposta validada em modelo SQLite na Continuidade 084.

O ingresso por evento admite apenas publicações puras com revisão
fixada e uma credencial dedicada, renovável e revogável. O servidor
continua desativado por padrão para essa entrada. A ativação para
loopback exige configuração explícita e ação de operador. A gestão da
publicação e a autoridade para admitir eventos permanecem distintas.

Adote uma chave idempotente por registro, com digest dos bytes
validados do evento. A transação de escrita relê credencial, geração e
capacidade. Ela grava a admissão, execução, evento e recibo em conjunto.
A rotação conserva a identidade do registro e o recibo. A revogação
impede novas admissões com a credencial removida. A fila existente
conserva o trabalho já confirmado e executa a publicação fixada.

A leitura do corpo tem limite de tamanho, prazo e teto de requisições
concorrentes. O contrato responde com recibo assíncrono para manter a
admissão independente da duração da execução. Esse recorte permite
validar o store antes de habilitar a superfície HTTP e antes de qualquer
avaliação de exposição para fora de loopback.
[Contrato e modelo](../phase-1/workflow-webhook-contract.md) ·
[Contrato de runtime](0004-runtime-contracts.md)

A Continuidade 085 aplica o contrato no SQLite v21 e exercita o
worker puro existente. A cópia gerenciada preserva os recibos e
remove os verificadores, com nova rotação e habilitação exigidas
após restaurar. O Rust valida e grava admissões pelo store. A
fronteira de sockets e a emissão de credenciais são o próximo
incremento.
[Store, migração e aceitação](../phase-1/workflow-webhook-store.md)

A Continuidade 086 registra a entrega e a gestão no listener
loopback existente somente quando a instância ativa a opção e
possui autenticação de operador. As solicitações verificam o
endereço do peer e mantêm a reserva de processamento durante a
operação SQLite. O teste de sockets cobre prazo real, pressão de
capacidade e revogação antes de terminar a leitura do corpo.
[HTTP e aceitação local](../phase-1/workflow-webhook-http.md)

A Continuidade 087 adiciona o catálogo de metadados e a consulta de
modo para operadores no Studio. O painel vincula os comandos à geração
revisada e exibe a credencial somente na resposta de emissão corrente.
A validação em Chromium cobre conflito, navegação por teclado e
logout durante uma rotação pendente.
[Studio e aceitação](../phase-1/studio-workflow-webhooks.md)
