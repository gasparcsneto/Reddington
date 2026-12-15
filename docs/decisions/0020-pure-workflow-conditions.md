# ADR 0020 · Condição binária em workflows puros

**Estado** · Proposta verificada em modelo SQLite na Continuidade 088.

O IR v3 representa condições tipadas e portas de origem em um grafo
com predecessor único. A condição é total sobre objetos validados e
sua saída mantém o objeto recebido. A porta `true` ou `false` pode
ter vários filhos. Uma porta sem ligação torna a condição a folha
ativa. Um único predicado por nó torna a decisão inspecionável e
reproduzível a partir da publicação e entrada fixadas.

Confirme seleção, saída, eventos, liberação de filhos e descarte de
subárvores em uma transação com fencing de lease. Um passo ignorado
registra a condição de origem e conserva zero tentativas. Voltar ao
store recupera a decisão já registrada. O resultado usa apenas folhas
executadas, incluindo a condição quando o caminho selecionado acaba
nela.

O formato versionado conserva os contratos existentes de IR v1 e
IR v2. O primeiro runtime do IR v3 será qualificado para admissão
manual. A seleção de revisão para agenda e webhook continua sob os
contratos já validados de IR v1.
[Especificação e aceitação](../phase-1/workflow-conditions-contract.md) ·
[Fila durável](0004-runtime-contracts.md)

A Continuidade 089 implementa o contrato no motor Rust e SQLite v22.
A admissão manual escolhe a revisão do IR, e o store reavalia a
condição sobre o checkpoint persistido sob o lease válido. O teste
HTTP verifica a classificação numérica após persistência, worker e
replay. O runtime usa decodificação JSON com `float_roundtrip` para
conservar o valor de ponto flutuante entre leituras.
[Motor e evidências](../phase-1/workflow-conditions-engine.md)

A Continuidade 090 integra portas de origem e configuração do
predicado ao Studio. A edição detecta suporte do navegador a tokens
numéricos de origem e transporte JSON bruto. A publicação e a execução
manual conservam inteiros, decimais e expoentes na transmissão. A
interface de execução mostra a decisão e a origem dos passos ignorados.
[Studio e aceitação](../phase-1/studio-workflow-conditions.md)
