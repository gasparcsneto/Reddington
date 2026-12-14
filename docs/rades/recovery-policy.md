# Política de recuperação

| Classe | Exemplos | Tratamento inicial |
|---|---|---|
| transient | Serviço temporariamente indisponível | Registrar prazo ou hipótese corretiva e tentar sob orçamento |
| environment | Worker abandonado, runtime ausente | Reconciliar artefatos e confirmar o ambiente |
| dependency | Lock ou fornecedor indisponível | Confirmar pin e testar uma alternativa autorizada ou bloquear |
| code / test | Defeito ou reprovação | Corrigir causa verificável e preservar a evidência anterior |
| permission / security | Acesso negado ou execução de efeito insegura | Bloquear e encaminhar ao responsável |
| licensing | Proveniência ou termos insuficientes | Bloquear e pedir decisão jurídica humana |
| budget | Limite atingido ou gasto não autorizado | Bloquear, preservar checkpoint e acionar responsável |
| human | Decisão de escopo, licença ou início de produto | Bloquear até aceite verificável |

Tarefa tem até três tentativas, com hipóteses corretivas distintas. O ledger valida distinção textual e o coordenador verifica se o diagnóstico é materialmente outro. No limite, dependentes permanecem impedidos e o seletor pode avançar uma tarefa independente. O operador preserva os registros e versiona um plano de retomada se um bloqueio for resolvido fora do ledger.

Após lease vencido, inspecione efeitos e artefatos de forma não destrutiva. Registre reconciliação com `recover ID CHECKPOINT` apenas depois de confirmar a condição do processo antigo. Um lease expirado não encerra processos nem reverte efeitos. Para efeitos externos, confirme recibos e utilize idempotência ou compensação autorizada. [Continuidade](continuity-policy.md)
