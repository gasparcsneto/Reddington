# Testes e benchmarks

## Plano de testes

| Faixa | Casos | Meio e evidência |
|---|---|---|
| Fase 0 · ledger | DAG, prioridade, transações, claim concorrente, lease vencido, retry e estado persistente | `python3 -m unittest discover -s tests -v`, em checkout com SHA exato |
| Fase 0 · referências | n8n manual, parcial, agendado, approvals e fila; Hermes busca, perfis, checkpoints e aprovação | Fixtures próprias, runtimes suportados, sem provedores ou destinos reais, pins, logs sanitizados e resultados por caso |
| Fase 1 · contratos | Schema, migração, validação, expressões e serialização canônica | Testes unitários de fixtures próprias, propriedades de round-trip e corpus sem payloads reais |
| Motor e storage | Estado, concorrência, dependências, cancelamento, idempotência, interrupção | Banco temporário, relógio controlado, sinks simulados, testes por falha de fronteira |
| Editor web | Edição, keyboard, modo touch, acessibilidade, importação e mensagens de erro | E2E Chromium e outro navegador suportado, amostras pequenas e grandes |
| Segurança e integração | Limites de ferramenta, isolamento de perfis, autorização, redação, quotas, replay e recuperação | Testes defensivos em fixtures locais, matriz de ameaças e evidências antes de habilitar capacidades |
| Portabilidade | Instalação local em Linux/macOS/Windows e navegador móvel | Matriz de build e testes contratuais por SO e arquitetura |

## Plano de benchmarks

- **Amostras.** Grafos lineares de 10, 100 e 1.000 passos, fan-out limitado, lotes de payload fixo, espera com recuperação e consultas de memória sobre corpus sintético. Seed, distribuição das entradas e modos de armazenamento ficam no relatório.
- **Métricas.** Vazão por segundo, latências p50/p95/p99, CPU, RSS, I/O e tamanho do estado. Medir tempo de recuperação e contagem de efeitos por chave de idempotência. Para modelos, medir TTFT, tokens físicos reportados, tempo de ferramenta e preço conforme configuração. Registrar campo ausente separadamente.
- **Reprodução.** Registrar commit e lock, sistema, CPU, RAM, storage, versões, configuração de concorrência e perfil de modelo. Informar aquecimento, duração, repetições, dispersão, comando e dados brutos.
- **Comparações.** Fixar escopo e condições entre stacks. Avaliar local primeiro. No distribuído medir saturação, backpressure e perda de workers. Para modelos locais, fixar pesos, quantização, contexto, aceleradores e orçamento de amostragem.
- **Status.** A [linha de base local](../phase-1/local-performance-baseline.md) mede o motor SQLite e o Studio em Linux com workloads sintéticos de até 100 nós. O plano reserva fan-out amplo, falhas sob carga, escalabilidade distribuída e outros sistemas operacionais para ensaios específicos.

[Modelo de ameaças](../../audit/security/threat-model.md)
