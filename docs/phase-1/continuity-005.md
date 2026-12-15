# Continuidade 005 · Operação local, ACP e Studio

## Base e governança

O PR #1 estava aberto em rascunho, com 86 arquivos alterados. O checkpoint
`9a31090541079d48cbd5365153dc4e6250273f8d` passou na execução
[49414995849](https://github.com/gasparcsneto/Reddington/actions/runs/49414995849).
A branch `feat/continuity-005` parte desse commit e tem como base de revisão
`docs/phase-0-audit`. Os resultados das continuidades anteriores permanecem
disponíveis nos artefatos originais. O PNG oficial é idêntico ao arquivo anexado
(SHA-256 `898474760b60dd23bb78d2a55fff479713db2a47a0079f43e5722beec6008790`).

## Recortes e evidências

| Critério | Resultado | Evidência |
|---|---|---|
| Workflow visual persistido e stream HTTP | Edição, drag, restrição de ciclo, persistência, execução, SSE e replay verificados em Chromium desktop. O teste reabre um resultado após reiniciar o servidor. | [Browser smoke](../../tests/browser_smoke.py) |
| Memória e ferramenta pura | Recuperação da memória em outra sessão e execução de `math.sum` no Studio em viewport de 390 × 844. O perfil sem a nota recebe 404. O autorizador de ferramentas puras rejeita IDs desconhecidos. | [Browser smoke](../../tests/browser_smoke.py), [testes Rust](../../tests/durable.rs) |
| Efeitos e auditoria | Destino local confirma a reserva, perde a resposta e recebe a mesma chave. O teste verifica uma única reserva, aprovação separada para liberação, negação de perfil e trilha sem payload. | [Serviço de teste](../../tests/effects_smoke.py) |
| Recuperação e cancelamento | Dois workers em processos independentes, retomada após reinício e backup verificado. Os testes SQLite exercitam lease vencido, fencing, cancelamento, backpressure e dead letter. Efeitos em voo com resultado ambíguo exigem reconciliação. | [Process smoke](../../tests/process_smoke.py), [testes Rust](../../tests/durable.rs) |
| ACP simulado | Inicialização v1, sessão nova e carregada, stream, evento de ferramenta, recusa de autorização, recusa de leitura, cancelamento cooperativo, timeout e processo encerrado. Contadores da fixture são sintéticos. | [Testes ACP](../../tests/test_acp_005.py) |
| Hermes fixado | ACP v1 negociou `loadSession=true`. Com Bubblewrap, abriu uma sessão e carregou o mesmo ID após reiniciar o processo. No ensaio de prompt offline houve um evento de texto sem conclusão válida e sem uso informado. Inferência e chamadas de ferramentas por um modelo real permanecem pendentes. | [Evidência ACP](evidence/continuity-005-acp.json) |
| Abstração de modelos | O Studio descobre o provedor determinístico pela API. O CLI oferece o contrato de streaming ACP com seleção por perfil, byte limit e passagem de contadores presentes. Seleção de rota desconhecida é rejeitada. | [Contrato](../../integrations/models.py), [API](../../src/main.rs) |
| Isolamento | O broker usa o socket fixado na configuração local. O CLI ACP exige Bubblewrap e usa rede, perfil e montagens isolados. | [ADR](../decisions/0005-local-effects-and-acp.md), [smoke do isolamento](../../tests/acp_isolation_smoke.py) |

O produto continua no modo local de operador confiável. O endereço de bind, os
limites do servidor e a guarda de origem já fazem parte desse modo. Para
multiusuário, priorizar autenticação do operador, identidade e ACL em memória,
execuções e auditoria. Atribuir CPU, RAM e concorrência ao conjunto de processos
antes de habilitar peers não confiáveis. Persistência do efeito, confirmação
do serviço e idempotência do receptor são garantias distintas.

Para testar o broker, use a fixture local com um banco novo. Para implantação
experimental, `REDDINGTON_EFFECTS_POLICY` aponta para um JSON com `socket`
absoluto, `replay_safe` e uma lista `grants`. Cada grant declara `profile`,
`workflow`, `revision`, `tool: "local.reservation"` e `compensate`. Sem
essa configuração o broker recusa solicitações. Os comandos de uso estão no
teste de contrato. O receptor da fixture é propositalmente mantido apenas em
memória e comprova deduplicação enquanto o processo controlado permanece ativo.
Para tolerar interrupção do próprio receptor, ele precisa persistir a chave
na transação de negócio.

## Provedores e sequência

| Família | Avaliação para um próximo incremento |
|---|---|
| OpenAI-compatible, Ollama, LM Studio e llama.cpp | Começar por um serviço local com stream, cancelamento e limites explícitos. Matriz de compatibilidade por servidor deve verificar chamadas de ferramentas e presença de uso. |
| Anthropic e Gemini | Protocolos, campos de uso e ciclos de ferramenta próprios. Avaliar depois de validar o contrato local e obter autorização para serviços externos. |
| MLX | Avaliar em hardware Apple com memória unificada e modelo licitamente disponível. |
| Hermes ACP | Reutilizar processo isolado e negociação. Acesso futuro a um modelo local requer um canal de inferência explicitamente autorizado. |

O Studio mantém o grafo de trigger manual e nós Set com portas JSON. O painel
de agente usa o perfil, a sessão, uma chave de memória e ferramentas puras.
Aprovação no canvas, nós de agente, gatilhos adicionais, condições, skills,
subagentes e controles de execução dependem da evolução da IR e da política
de autorização. No próximo incremento, ligar um único serviço de inferência
offline a uma rota explícita e verificar no navegador streaming de modelo e uso
de ferramenta com aprovação. Depois desse contrato, avaliar MCP por transporte
local e manifesto de capacidades. A política de memória compartilhada deve
definir identidade, ACL e retenção antes de indexar conteúdo para busca
semântica. Skills versionadas, delegação, metas e Kanban seguem o mesmo gate
de identidade e autorização. Multiagentes continuam sob demanda. Os dados
dos pilotos anteriores permanecem inconclusivos para expansão da equipe.

## Medição

Em Linux, execute `cargo build --locked` e `cargo build --release --locked`.
Em cada build use `python3 tests/runtime_benchmark.py --build debug --runs 30
--nodes 20 --concurrency 4` e troque `debug` por `release` para a segunda
amostra. O harness mede startup até o bind, latência HTTP com polling de 20 ms,
throughput, tempo de CPU do servidor, amostras de RSS e crescimento dos
arquivos DB/WAL/SHM. A medida de restart inclui parada limpa e verificação
de um resultado persistido. O harness divide builds e mantém o mesmo modo
SQLite durável. Os valores são de um host com amostra curta. O teste de Studio mede carregamento e layout de grafos persistidos com 20 e 100 nós em desktop e viewport móvel. A medição inclui navegação, requisições locais e dois frames após a montagem das arestas. A recuperação cronometrada após interrupção abrupta, o uso real de tokens, o custo por tarefa e a energia permanecem pendentes.

[Build debug](evidence/continuity-005-debug.json) ·
[Build release](evidence/continuity-005-release.json) ·
[Studio](evidence/continuity-005-studio.json) ·
[Telemetria RADES](../rades/token-telemetry.md)
