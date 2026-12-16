# Rotas nomeadas no Studio

Use **＋ Switch** para acrescentar um nó com regras ordenadas e
uma rota de fallback. O inspetor usa as mesmas comparações
tipadas da condição binária. Mover uma regra altera a prioridade.
Renomear uma rota atualiza suas conexões no rascunho. Para remover
uma regra conectada, redirecione os destinos primeiro. A publicação
registra o novo arranjo em uma revisão.
[Contrato das rotas](workflow-switch-contract.md)

Selecione **Source route** no nó que recebe a saída. Uma
junção escolhe a rota de cada entrada nomeada em **Source output**.
Ao inspecionar um run, **Selected routes** mostra a escolha gravada.
O canvas destaca a conexão escolhida quando exibe a revisão executada.
Os eventos mantêm o nome gravado. Na execução parcial, o desenho distingue
conexões fora do plano das rotas descartadas. O plano e o replay
mantêm as portas da revisão fixada.
[Motor e API](workflow-switch-engine.md) ·
[Execução parcial no Studio](studio-workflow-partial-execution.md)

Os testes Chromium usam desktop e smartphone. Eles cobrem edição
por teclado, validação de nomes, reordenação, atualização de
conexões após renomeação, fallback sem saída conectada, junção,
saída tipada, inspeção do recorte e seu replay. Também verificam
a exportação e a importação de uma revisão anterior, com execução
explícita após a abertura do workflow importado.
[Evidência](evidence/studio-workflow-switch.json)
