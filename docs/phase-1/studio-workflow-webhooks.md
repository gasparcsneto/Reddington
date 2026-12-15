# Webhooks locais no Studio

**Workflow webhooks** aparece no editor para operadores autenticados.
O painel informa se `REDDINGTON_WORKFLOW_WEBHOOKS=local` está ativo no
servidor. Com o ingresso habilitado, o catálogo mostra dez registros
por página, com estado, geração, endpoint e publicação fixada.
A configuração usa as permissões e o listener loopback do servidor.
[Ativação e contrato HTTP](workflow-webhook-http.md)

**New webhook** abre o formulário para criar um registro pausado.
O workflow aberto e sua publicação são o preenchimento inicial.
O operador pode informar outro ID e outra revisão antes de criar o
registro. A revisão escolhida aparece na confirmação de habilitação,
rotação e revogação. Cada comando usa a geração que o operador revisou.
Em caso de conflito, o Studio atualiza o registro e pede nova revisão.

O campo **Webhook credential** exibe o valor da emissão atual, recebido
na criação ou rotação. O valor fica no campo somente leitura da página
até o operador limpar o campo, executar outra ação, fechar a seção ou
a página, ou sair da sessão. As consultas do catálogo e do registro
carregam metadados. Uma emissão cujo retorno chega depois do logout
é descartada pelo painel.

## Aceitação

O teste local executa Chromium em 1440 × 900 e 390 × 844 com API Rust
e SQLite reais. Ele verifica modo desativado, escopo de operador,
catálogo paginado, navegação por teclado, revisão fixada, conflito de
geração, rotação, revogação, ausência do token em armazenamento do
navegador e limpeza de uma resposta atrasada após logout. Um webhook
configurado pelo Studio admite uma execução real na revisão 1 mesmo
com a revisão 2 publicada. A CI também verifica a API de descoberta e
catálogo em loopback.
[Teste de navegador](../../tests/studio_workflow_webhooks_smoke.py) ·
[Evidência](evidence/studio-workflow-webhooks.json) ·
[Checkpoint](../rades/studio-workflow-webhooks-state.json)
