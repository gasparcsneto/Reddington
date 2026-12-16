# Rascunho e publicação no Studio

Em **Workflow draft**, o operador pode abrir o documento atual para
edição em rascunho. **Save draft** grava uma geração, com a revisão-base
e o ID do workflow visíveis. Em **Saved drafts**, o operador pode reabrir
uma geração pelo ID, inclusive quando o workflow ainda não foi publicado.
Um rascunho sem gatilho manual pode receber o primeiro gatilho no canvas.

**Review publication** mostra a geração salva e sua revisão-base antes
da ação explícita de publicar. Qualquer edição invalida uma revisão que
ainda não foi enviada. Se a resposta se perder, **Retry publication**
envia o mesmo par de geração e base e recupera o recibo do servidor.
Em conflito, o operador pode reabrir a geração persistida ou escolher
**Rebase draft**. O rebase mantém as edições locais, atualiza a base e
exige um novo salvamento antes da publicação. Quando a geração remota
mudou, o operador precisa abrir a geração mais recente.

Em modo rascunho, a execução integral usa a revisão publicada
mostrada no cabeçalho. O botão de execução fica indisponível quando
ainda não há publicação. Controles vinculados à topologia executável,
como execução parcial, ficam indisponíveis nesse modo. A abertura
normal de revisões e a publicação protegida de workflows MCP mantêm
o fluxo existente.

Os testes em Chromium desktop e smartphone verificam salvamento sem
publicação, abertura após novo login, revisão explícita, perda de
resposta, execução de revisão publicada, conflito e rebase, além de
escopo de operador.

[Evidência](evidence/workflow-publication-studio.json) ·
[Checkpoint](../rades/workflow-publication-studio-state.json)
