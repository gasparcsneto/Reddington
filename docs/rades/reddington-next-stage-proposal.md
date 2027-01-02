# Proposta de evolução do Reddington Studio

**Estado: proposta para decisão do proprietário.** A referência de
planejamento é a matriz de `consolidate/v0.1-editor` no SHA
`d9c6adb6efcf25b19e2dd39dd7b5e5cdf7456f3b`. Ela registra 241 linhas,
com 55 completas, 127 parciais, 49 ausentes, nove fora do plano e uma
sem verificação. [Matriz fixada](https://github.com/gasparcsneto/Reddington/blob/d9c6adb6efcf25b19e2dd39dd7b5e5cdf7456f3b/docs/PARITY_MATRIX.md) ·
[Limites da versão](https://github.com/gasparcsneto/Reddington/blob/d9c6adb6efcf25b19e2dd39dd7b5e5cdf7456f3b/docs/RELEASE_READINESS.md)

## Primeiro lote proposto

Concluir um fluxo local de **diagnóstico e retomada de execuções**.
O operador abre a execução pelo Canvas ou pelo Chat, identifica o estado
persistido, reconecta ao stream quando há histórico disponível e vê a mesma
decisão de elegibilidade de retomada nos dois pontos de entrada. Quando
houver efeito externo pendente, incerto ou confirmado, a política de replay
mantém a execução bloqueada e o Studio apresenta a razão do bloqueio.

A proposta apoia-se nas linhas parciais de filtros do histórico e retomada
do stream por sequência. Reutiliza a fila, os recibos, os checkpoints e a
identidade de workspace. O lote deve começar com workflows locais de
escopo puro, com recuperação e cancelamento exercitados por falhas
controladas. Execução externa e promoção em produção têm etapas de
qualificação próprias.

## Critérios de entrega

1. O Canvas e o Chat apresentam o mesmo estado do run, a revisão fixada e
   o motivo de uma recusa. Respostas paginadas e eventos persistidos
   respeitam workspace e permissões.
2. Uma desconexão de navegador e uma reinicialização do processo são
   cobertas por testes de integração. A sequência de eventos mostra
   lacunas explícitas e rejeita retomadas que violariam a proteção de efeitos.
3. Os testes cobrem cancelamento, concorrência, falhas e regressões em
   workflows já publicados. O benchmark registra latência p95, memória e
   tempo de recuperação na mesma máquina e configuração antes e depois.
4. Documentação e matriz seguem o comportamento observado. A validação é
   feita por lote e com CI no SHA exato antes de qualquer integração
   autorizada.

## Evolução posterior

Com a recuperação do Studio validada, avaliar um piloto textual do
Hermes com adesão explícita por ambiente e por perfil e as mesmas garantias
de manifesto, isolamento e cancelamento do ensaio. A integração de
PostgreSQL distribuído segue uma decisão independente de implantação.
Uma eventual reativação do App dedicado exige nova autorização e
rotação da chave, de acordo com o [encerramento do RADES](operational-closure.md).

A decisão solicitada é autorizar o primeiro lote ou redefinir sua
prioridade. A implementação, a ativação de credenciais e os disparos
automáticos dependem dessa decisão.
