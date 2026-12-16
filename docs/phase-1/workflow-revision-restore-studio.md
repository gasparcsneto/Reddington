# Restauração de revisão no Studio

Abra **Workflow draft**, indique a revisão publicada de origem e
selecione **Review restoration**. A revisão de origem, a publicação
ativa e a geração substituída aparecem antes da confirmação. Sem
rascunho, a confirmação informa que será criada uma nova geração.

A confirmação exige uma sessão de operador e mantém a edição local na
tela até recuperar um recibo válido. Edições locais precisam ser salvas
antes da confirmação. Quando a geração ou a publicação muda, o Studio
mostra o conflito e preserva a visão atual. Se a resposta se perder,
**Retry restoration** repete a mesma chave e os mesmos seletores no
contexto atual. O Studio compara o recibo à geração durável e à publicação
antes de abrir o rascunho. Uma troca de workflow ou fim de sessão descarta
respostas antigas na tela. Para retomar após sair da tela, consulte o
rascunho salvo mais recente pela biblioteca.

A publicação continua como uma operação explícita. A restauração preserva
runs vinculados à publicação e respeita o gate MCP do store. O teste
Chromium opera com dois usuários sintéticos, controle por teclado,
perda de resposta e troca de workflow durante uma confirmação.

[Evidência](evidence/workflow-revision-restore-studio.json) ·
[Checkpoint](../rades/workflow-revision-restore-studio-state.json)
