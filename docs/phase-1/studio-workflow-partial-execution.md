# Execução até um nó no Studio

O operador seleciona um nó de uma revisão salva e usa
**Run to selected node**. A confirmação mostra a revisão publicada,
o destino e a entrada JSON. Alterar o grafo, a entrada, o destino,
a revisão ou a sessão invalida a confirmação e oculta respostas
pendentes daquele pedido. O botão fica desativado enquanto há
alterações de grafo ou configuração para salvar. Publicações
protegidas e destinos que dependem de chamadas exigem execução
integral.
[API e fila](workflow-partial-execution-engine.md)

O painel de resultado mostra o destino, a revisão executada, o
estado do destino e o plano efetivo, com nós, estados, conexões e
portas retornados pelo servidor. A interface
distingue os nós fora do recorte quando o editor mostra a
mesma revisão. Se uma condição descartar o destino, o painel
apresenta o estado descartado e o histórico conserva o escopo. A
solicitação de reserva externa fica desativada ao inspecionar um run
parcial. A API também valida esse vínculo.

Se a confirmação do servidor se perder ou exceder 15 segundos,
**Retry confirmed partial run** repete o corpo e a chave já
confirmados. A chave fica somente na memória da página. Depois de
trocar de vista ou sessão, o operador consulta o histórico para
verificar se uma solicitação anterior foi admitida. Sair da tela
pode interromper a leitura do recibo. Um run admitido continua
sujeito ao seu próprio comando de cancelamento.

**Replay partial run** repete o escopo e a revisão fixados.
**Run workflow** executa a publicação completa. O histórico
identifica os runs parciais pelo nó de destino.

## Aceitação

O Chromium testou desktop e smartphone, com navegabilidade por
teclado. O teste local cobre destino descartado e bem-sucedido,
nós fora do recorte, portas, entrada decimal, replay e execução
completa. Também cobre revisão a salvar, resposta descartada após
troca de publicação ou sessão, repetição de um recebimento perdido
com a mesma chave, histórico após reinício do servidor e bloqueio
da reserva externa.
[Evidência](evidence/studio-workflow-partial-execution.json)
