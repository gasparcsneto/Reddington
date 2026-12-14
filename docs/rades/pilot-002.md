# RADES · comparação controlada 002

A rodada reutilizou os dois pesquisadores nativos da Fase 0, sem ampliar a concorrência. O coordenador resolveu primeiro os dois casos abaixo. Cada pesquisador recebeu um caso com o mesmo enunciado, como texto curto e sem pedido de ferramentas ou acesso ao repositório. A repetição foi intencional para a comparação. Nenhuma pesquisa anterior foi refeita. [Piloto 001](multi-agent-policy.md)

## Casos e rubrica

Cada campo vale um ponto. `deliveries` conta entregas e reentregas. `effects` conta inserções confirmadas por chave. `acks` conta ACKs aceitos. `staleAcksRejected` conta ACKs rejeitados por fencing. `crashCommit` é a relação entre a queda explícita e o commit, em string `antes` ou `depois`. `deduped` conta conflitos na restrição UNIQUE. A expiração de lease é um evento distinto de queda.

| Caso | Sequência sintética | Gabarito |
|---|---|---|
| R | q1/alpha chega a W1, que confirma o efeito e cai antes de ACK. W2 recebe q1 novamente, encontra UNIQUE e confirma ACK. W2 recebe q2/alpha, encontra UNIQUE e confirma ACK. W1 recebe q3/beta e perde lease antes de gravar. W2 recebe q3, confirma efeito e ACK. O ACK tardio de W1 é rejeitado. | 5 entregas, alpha=1 e beta=1, 3 ACKs, 1 rejeição, depois, 2 conflitos |
| J | W1 recebe q4/gamma, cai antes de confirmar e reverte a transação. W2 recebe q4 e confirma efeito e ACK. W2 recebe q5/gamma, encontra UNIQUE e confirma ACK. W1 recebe q6/delta e perde lease antes de gravar. W2 recebe q6, confirma efeito e ACK. O ACK tardio de W1 é rejeitado. W2 recebe q7/epsilon e confirma efeito e ACK. | 6 entregas, gamma=1, delta=1 e epsilon=1, 4 ACKs, 1 rejeição, antes, 1 conflito |

| Medida | Individual | Dois pesquisadores em paralelo |
|---|---|---|
| Tempo de parede observado | 12 s da marca de início ao registro dos dois resultados | Os dois resultados foram recebidos dentro da janela de 30 s entre o marco pré-despacho e a segunda coleta. Essa janela inclui a orquestração e trabalho intercalado do coordenador. |
| Qualidade e cobertura | 12 de 12 campos corretos | 11 de 12 na primeira passagem. Os dois casos e os 12 campos foram cobertos. |
| Correções | Nenhuma | Uma revisão de contrato. O caso R retornou um objeto com as relações de dois eventos em vez de uma string sobre a queda explícita. Após esclarecimento, 12 de 12 corretos. |
| Coordenação | Uma coleta interna | Dois acionamentos, uma solicitação de correção e três retornos. Tempo isolado de coordenação indisponível. |
| Trabalho duplicado | Dois casos | Os mesmos dois casos, sem duplicação entre pesquisadores. As quatro resoluções iniciais ocorreram por desenho do experimento. |
| Tokens e custo | Indisponíveis | Indisponíveis. Tempo de ferramentas externas não se aplica ao exercício. |

Marcas UTC de 2026-12-14. Início individual 16:43:00, registro individual e marco pré-despacho 16:43:12, primeira coleta 16:43:32 e segunda 16:43:42. A correção foi coletada mais tarde, após trabalho de laboratório intercalado. A janela total até a correção não é uma medida do tempo ativo do pesquisador.

O coordenador conhecia os casos ao preparar a rubrica. A amostra é de dois casos pequenos, sem randomização e com instrumentação diferente por modo. O ganho de tempo e o custo relativo são **inconclusivos**. Manter decisões mecânicas no ledger e usar pesquisadores sob demanda quando a tarefa exige verificação humana ou interpretação independente.
