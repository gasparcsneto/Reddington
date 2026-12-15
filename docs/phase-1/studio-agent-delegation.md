# Delegações puras no Studio

Com a inferência local e `REDDINGTON_DELEGATION_PROFILES` habilitadas,
o Studio oferece **Delegate a local task** após concluir um turno privado.
O catálogo vinculado ao turno consulta `GET …/model-turns/{parent}/delegations`.
A API verifica o mesmo vínculo entre perfil, login, sessão e turno concluído
usado na aprovação. O catálogo geral do perfil continua disponível pela
rota `GET /api/agents/{profile}/delegation-tools`.
[API de delegação](../../src/delegation_api.rs)

1. Selecione uma ferramenta pura e informe o argumento JSON.
2. Em **Review delegation**, confira a ferramenta, a revisão SHA-256 e o
   argumento que será enviado. Alterar a ferramenta ou o argumento invalida
   a revisão. A revisão e o resultado preservam os dígitos dos inteiros de
   64 bits no Chromium usado para a validação.
3. Selecione **Approve and run**. Uma nova tentativa da mesma confirmação
   reutiliza a chave do pedido enquanto a revisão permanecer aberta.
4. Acompanhe o estado e os eventos. Pendências são consultadas a cada
   500 ms. **Cancel delegation** solicita cancelamento no servidor.
   **Refresh delegation** consulta novamente o recibo e seus eventos.

Alterar o turno, a sessão ou o provedor, iniciar outro turno ou sair da
conta cancela a consulta local e limpa a interface. A aba usa apenas
memória para a revisão e o recibo exibido. Um resultado atrasado do turno
anterior é ignorado. O servidor continua a validar a sessão em cada pedido.

## Evidência

O teste usa Chromium headless em 1440 × 900 e 390 × 844 com o servidor
Rust e SQLite reais. O provedor SSE em loopback produz o turno pai.
O dispatcher executa a soma com resultado exato acima da faixa segura
de JavaScript. Um gatilho exclusivo do banco de teste atrasa a admissão
ao worker da segunda ferramenta para exercitar o cancelamento em fila.
O teste também verifica teclado, invalidação de revisão, opt-in, troca
de turno durante uma resposta e recusa do catálogo após novo login.

O incremento seguinte especifica os objetivos persistentes do perfil,
com transições explícitas e recuperação de estado.
[Teste de navegador](../../tests/studio_delegation_smoke.py) ·
[Evidência](evidence/studio-agent-delegation.json) ·
[Checkpoint](../rades/studio-agent-delegation-state.json)
