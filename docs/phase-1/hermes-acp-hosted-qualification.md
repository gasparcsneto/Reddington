# Qualificação operacional do Hermes ACP

Em 2 de janeiro de 2027, o run protegido 53229033428, tentativa 1,
qualificou a supervisão ACP do perfil de texto `acp-text-v1` em Ubuntu
26.04 hospedado pelo GitHub. O App iniciou o run no SHA
`973ad4008b163efb6624846060e364ef112cfbaa`. A entrega privada reconstruiu o
bundle e o verificador aceitou a revisão independente em
`rades-hermes-approved` para os digests de manifesto e archive daquela
tentativa. [Execução protegida](https://github.com/gasparcsneto/Reddington/actions/runs/53229033428) ·
[CI no SHA exato](https://github.com/gasparcsneto/Reddington/actions/runs/53225509269) ·
[Reconstruções independentes](https://github.com/gasparcsneto/Reddington/actions/runs/53225484498)

| Critério | Evidência observada |
| --- | --- |
| Primeiro turno real | Terminou com `end_turn`, 10 eventos de texto e 11 tokens de saída contabilizados. |
| Cancelamento ativo | O teste enviou SIGINT após o primeiro evento de texto, enquanto a árvore ainda estava ativa. O operador devolveu `cancelled` com código 130. |
| Recuperação no mesmo slot | O teste interrompeu o operador por SIGKILL, verificou a remoção da tentativa anterior e completou outro turno no mesmo slot, com 10 eventos de texto e 11 tokens de saída. |
| Limites efetivos | O cgroup registrou 1 CPU, 2 GiB de memória, zero swap e 64 PIDs. A checagem de armazenamento exigiu scratch privado e gravável de até 64 MiB e bundle selado somente para leitura. |
| Limpeza | O supervisor esperou a árvore esvaziar, removeu o cgroup e o perfil com os sockets e liberou a reserva. O job confirmou a limpeza da unidade e do bundle reconstruído. |

As verificações de montagem, armazenamento, cancelamento e limpeza são
parte dos asserts no commit ensaiado. O registro de conclusão inclui a
saída estruturada do teste. [Teste fixado](https://github.com/gasparcsneto/Reddington/blob/973ad4008b163efb6624846060e364ef112cfbaa/scripts/rades/qualify-hermes-turns.py) ·
[Registro de evidência](evidence/hermes-acp-hosted-qualification.json)

O lançador registrou a revogação do token de instalação após avançar o ref.
O proprietário confirmou a exclusão do secret do Environment e a suspensão
da instalação do App. A última chave privada ficou retida pela exigência de
substituição reportada pelo proprietário. Uma reativação depende de
autorização expressa e rotação da chave. A conclusão qualifica a supervisão
do perfil de texto em executor compatível. A ativação geral em perfis do
produto segue os controles de implantação.
[Recibo do lançador](https://github.com/gasparcsneto/Reddington/actions/runs/53226742959)
