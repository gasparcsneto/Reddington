# Rotinas por perfil no Studio

O painel **Routines** aparece para membros autenticados do
perfil. A lista mostra as rotinas em páginas de dez. Abra uma
rotina para revisar sua revisão, status e próximo horário.

1. Use **New routine** para informar chave, título, início UTC e
   frequência. Selecione **Once** para um horário único ou
   **Fixed interval** para repetir. Os campos de intervalo e
   tolerância usam segundos e aceitam precisão de milissegundos.
2. Escolha a política para horários perdidos. **Skip missed time**
   descarta o atraso fora da tolerância. A outra opção registra
   somente o horário vencido mais recente, se estiver dentro de
   24 horas.
3. A rotina começa pausada. Use **Enable routine** para habilitar
   a agenda. **Pause routine** suspende novos horários e permite
   editar a configuração. A criação de ocorrências depende da
   lista de perfis do supervisor no processo local.
4. Em **Routine history**, selecione decisões de planejamento,
   ocorrências ou mudanças de configuração. Cada coleção tem
   paginação própria, e o usuário pode retornar à mesma página
   ao alternar de coleção. Use **Refresh routines** para
   consultar os dados mais recentes.

Os horários no painel são UTC independentemente do fuso do
navegador. O cliente usa a revisão exibida nos comandos. Ao
encontrar conflito, carrega o estado atual e pede que o usuário
o revise. Se a escrita ficar incerta, os comandos aguardam uma
atualização dos dados. Ao sair da sessão, o painel remove dados
do perfil e descarta respostas atrasadas. As ocorrências
registradas permanecem inertes.
[API de rotinas](profile-routines-api.md) ·
[Configuração do supervisor](profile-routines-supervisor.md)

O teste Chromium usa o servidor Rust e SQLite em loopback, com
1440 × 900 e 390 × 844 e fuso de navegador America/Sao_Paulo.
Verifica foco por teclado, precisão UTC, revisão, paginação e
isolamento após logout. Os registros usados para as páginas de
histórico foram semeados em SQLite para controlar a quantidade.
O teste de processo do supervisor verifica separadamente a
geração dos registros.

O próximo incremento especifica entrega condicional para um
destino local com autorização explícita e identidade durável.
Os testes do contrato usarão um modelo independente e inerte.
[Teste Chromium](../../tests/studio_profile_routines_smoke.py) ·
[Evidência](evidence/studio-profile-routines.json) ·
[Checkpoint](../rades/studio-profile-routines-state.json)
