# The three programs' tests run when their executables are given, built
# from the same commit: ETF_PORT_DUCKPORT, ETF_PORT_OXIPORT,
# ETF_PORT_TANTIPORT.
programs =
  for {tag, variable} <- [
        duckport: "ETF_PORT_DUCKPORT",
        oxiport: "ETF_PORT_OXIPORT",
        tantiport: "ETF_PORT_TANTIPORT"
      ],
      System.get_env(variable) in [nil, ""],
      do: tag

ExUnit.start(exclude: programs)
