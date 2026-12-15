# ADR 0006 · Aprovação MCP na execução versionada

**Estado.** Contrato aceito para orientar o próximo lote. A capacidade ainda
aguarda implementação e testes de integração.

O primeiro nó MCP de workflow usa uma fixture pura local, argumentos
literais e um documento v2. O armazenamento fixa a revisão na admissão do
run. O supervisor exige aprovação do operador para a execução e o nó
específicos, incluindo o protocolo, o esquema, os argumentos e o pacote da
fixture. Uma aprovação da API avulsa pertence ao seu próprio fluxo.

A reserva do despacho consome a aprovação e grava lease e evento na mesma
transação SQLite. O processo começa depois do commit. O custo dessa
escolha é a possibilidade de consumir a aprovação sem ter iniciado o
peer, caso o supervisor caia entre o commit e o spawn. Em qualquer
interrupção após a reserva sem resultado durável, o nó fica terminal
com resultado incerto. O operador pode criar outro run na revisão
original e aprová-lo. O armazenamento protege uma reserva por nó do
run. O efeito ou a confirmação externa permanecem garantias distintas.

O supervisor autenticado do login emissor pode reservar o despacho. A
fila comum continua executando os tipos v1. O snapshot de resultado e a
liberação dos filhos continuam atômicos. O contrato preserva layout,
seleção e interpretação do documento v1. [Contrato e critérios](../phase-1/mcp-workflow-spec.md) ·
[ADR do runtime](0004-runtime-contracts.md)

## Verificação no store

O esquema SQLite 7 mantém a proposta e as gerações de aprovação em
tabelas próprias. O passo aprovado fica fora da fila comum. A
transação especializada consome o recibo e cria a lease com epoch. A
migração, as disputas entre conexões e a recuperação são reproduzíveis
a partir do relatório do lote. A barreira de login vivo e a verificação
dos bytes do pacote pertencem ao supervisor emissor.
[Implementação e evidências](../phase-1/mcp-workflow-store.md)

## Integração do supervisor

A capacidade de workflow usa opt-in local e um teste de namespaces na
inicialização. O pacote da fixture acompanha o binário e é copiado para
execução privada com hash verificado. A ação explícita de despacho é
separada da aprovação. O supervisor limita uma chamada em andamento,
compartilha a barreira de revogação com a identidade local e verifica a
lease antes de iniciar e durante a execução.
[Integração e evidências](../phase-1/mcp-workflow-dispatch.md)

## Aprovação pelo Studio

O editor usa a revisão fixada pelo run para apresentar a proposta.
Revisão, aprovação e despacho permanecem ações distintas do operador.
A continuidade integra a regressão com um peer lento em isolamento
real para verificar cancelamento após a reserva e liberação da vaga.
[Evidências do Studio](../phase-1/studio-mcp-workflow.md)
