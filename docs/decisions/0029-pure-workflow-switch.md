# ADR 0029 · Seleção pura ordenada com portas nomeadas

**Estado** · Validada no modelo, no motor Rust com SQLite v31, na API local e no Studio.

O IR v9 representa as regras do Switch em uma lista publicada. Aplica
os predicados tipados da condição binária e escolhe a primeira
correspondência. O fallback obrigatório torna a seleção total.
Cada execução produz um único caminho nominal, com fanout pelas
conexões ligadas àquela porta. Documentar a ordem como parte do
IR permite reproduzir o resultado da revisão fixada.

Uma prioridade numérica introduziria empates e uma regra adicional
de desempate. Encadear nós binários exigiria repetir o checkpoint
para cada teste e alteraria as portas visíveis. A lista ordenada
permite persistir uma decisão no checkpoint de um único nó.

A conexão nominal usa um campo próprio e conserva as portas fixas
do IR anterior. O runtime pode migrar com colunas opcionais para as
entradas, o step e o evento da rota. A fila conserva a transação de
fencing que grava a decisão, libera os destinos selecionados e
descarta as demais entradas. A projeção parcial transporta o nome
original da porta e o replay mantém o plano fixado.
[Contrato e aceitação](../phase-1/workflow-switch-contract.md) ·
[Motor e validação HTTP](../phase-1/workflow-switch-engine.md) ·
[Aceitação visual](../phase-1/studio-workflow-switch.md)
