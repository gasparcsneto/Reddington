# ADR 0026 · Retenção opt-in de detalhes de execução

**Estado** · Validada no modelo, no store Rust, na API local SQLite v29 e no Studio.

A política de retenção opera por workflow. A aplicação local
exige uma prévia e confirmação de um lote pequeno. O corte fica
fixado à sessão de revisão, e a transação confere novamente os
vínculos dos IDs escolhidos. Efeitos, gatilhos idempotentes,
replays e árvores de subworkflows conservam suas evidências.

O registro compacto mantém o endereço de uma execução expirada
e indica que seus detalhes estão indisponíveis. Isso evita
reutilizar IDs de execução. Um evento sanitizado avança o cursor
antes da remoção de eventos detalhados. O evento e o recibo
integram a mesma transação.

A remoção de toda a execução exigiria realocar IDs monotônicos e
resolver mais vínculos históricos. Uma política que preservasse
todo o payload em um arquivo externo deslocaria o armazenamento
de dados e a responsabilidade de acesso. O recorte inicial reduz
os dados acessíveis no store ativo, com publicações preservadas.
O efeito sobre uso de espaço físico, WAL e backups depende de
políticas operacionais e deve ser medido em outro incremento.
[Contrato e aceitação](../phase-1/workflow-run-retention-contract.md)
[Integração do store](../phase-1/workflow-run-retention-store.md)
[Fronteira da API e verificação de prévia](../phase-1/workflow-run-retention-api.md)
[Aceitação visual](../phase-1/studio-workflow-run-retention.md)
