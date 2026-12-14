# Eficiência de tokens e recursos

A primeira versão usa planejamento determinístico, um claim ativo, validação por unittest e de-duplicação por ID no plano. Bundle de contexto para uma tarefa inclui pergunta, pin, paths e contrato de saída. Prefira hash mais diff para reanálise e comandos locais para checagens repetíveis.

| Medida | Implementação inicial ou critério de evolução |
|---|---|
| Ativação sob demanda e particionamento | Coordenador único por padrão. Papel independente só quando a pesquisa ou revisão justificarem. |
| Análise incremental e cache de evidências | Usar pin, hash do artefato e versão do método como chave. Revalidar quando qualquer um mudar. |
| Compressão e cache semântico | Avaliar após repetição mensurada. Cache por identidade, versão de política e configuração de modelo. Validar falsos positivos e invalidar na mudança. |
| Roteamento, limites e parada | Decisão manual de orçamento por tarefa, até três tentativas. Futuro enforcement automatizado exige telemetria disponível e fonte de preço. |
| Eventos e concorrência adaptativa | Ledger e checkpoints manuais. Automatizar acionamento depois de demonstrar necessidade. |

Métricas têm unidade, método e condição. Tokens reportados pelo provedor são medidos. Qualquer estimativa explicita algoritmo e versão. Nesta sessão a telemetria de tokens e custo total não esteve disponível. [Piloto](multi-agent-policy.md)

A Continuidade 003 verificou alternativas de coleta por respostas de API, convenções OpenTelemetry e estimativa versionada. A instrumentação do ambiente continua sem medição por agente. [Telemetria](token-telemetry.md)
