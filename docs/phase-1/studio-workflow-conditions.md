# Condições no Studio

Use **Condition** no editor para converter uma revisão pura em um
documento IR v3. As conexões existentes recebem a porta de origem
`main`. O inspetor configura um caminho JSON de chaves, um operador de
comparação e, quando exigido, um literal tipado. O canvas distingue as
saídas True e False. Selecione um filho para escolher **Previous node**
e **Previous output**. O modo de edição do MCP conserva seu contrato
de versão próprio.
[Contrato IR v3](workflow-conditions-contract.md) ·
[Motor Rust](workflow-conditions-engine.md)

A execução manual usa a publicação salva. O resultado mostra a porta
selecionada em `chosen_port` e identifica a condição que descartou um
passo em `skipped_by`. O histórico permite repetir a execução na
publicação e com a entrada originais depois de uma edição do grafo.

## Tipos numéricos e suporte do navegador

O Studio usa a origem dos tokens numéricos fornecida por `JSON.parse`
e `JSON.rawJSON` para conservar números que a serialização padrão do
JavaScript alteraria. Isso vale para o JSON de entrada, os campos Set
carregados ou editados e a visualização do resultado. `1`, `1.0` e
`1e0` chegam ao servidor com sua representação no pedido. O motor
persiste decimais e expoentes como valores de ponto flutuante e pode
apresentá-los em formato decimal canônico ao reabrir. Um inteiro com
mais dígitos do que o JavaScript representa exatamente pode passar por
um campo JSON sem ser arredondado pelo editor. Os literais inteiros
de condição seguem o intervalo exato do contrato.

O editor orienta o uso da API ao abrir ou criar IR v3 em navegadores
sem suporte às duas operações JSON necessárias. Para o IR v1 e o modo
MCP, o editor continua usando as operações disponíveis no navegador.

## Aceitação

O Chromium foi exercitado em 1440 × 900 e 390 × 844 com teclado,
servidor real, SQLite e worker. O teste cria os ramos, define suas
portas, rejeita literal de condição decimal, publica, reabre a revisão
com campo de inteiro grande e verifica os bytes enviados para `1`,
`1.0` e `1e0`. O histórico identifica passos descartados e repete a
revisão original depois de alterar o predicado. Um teste local com a
capacidade JSON desativada confirma a orientação explícita para a API.
[Teste de navegador](../../tests/studio_workflow_conditions_smoke.py) ·
[Evidência](evidence/studio-workflow-conditions.json) ·
[Checkpoint](../rades/studio-workflow-conditions-state.json)
