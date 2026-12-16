# ADR 0028 · Recorte explícito de execução por destino

**Estado** · Validada no modelo, na fila Rust SQLite v30, na API de operador e no Studio.

Executar até um nó produz uma execução isolada a partir de uma
publicação fixa e de entrada explícita. O planejador escolhe
os ancestrais do destino e registra o recorte. A fila admite
somente steps e conexões desse plano. A publicação original
identifica os dados de nó e o histórico registra o destino.

A versão inicial repete computações puras do recorte. Reusar
checkpoints de outra execução exigiria provas adicionais de
proveniência, revisão, validade e autorização. Persistir um
workflow temporário criaria uma publicação de revisão e escopo
adicionais. A projeção ligada ao run mantém o catálogo e a
identidade da publicação fora do planejamento da execução.

O recibo de admissão vincula chave de idempotência, destino,
modo, revisão e entrada. Replay reutiliza o plano e as
tentativas usam o fencing normal da fila. A vinculação de
efeitos externos exige um run integral elegível.
[Contrato e testes](../phase-1/workflow-partial-execution-contract.md)
[Engine e API](../phase-1/workflow-partial-execution-engine.md)
[Aceitação visual](../phase-1/studio-workflow-partial-execution.md)
