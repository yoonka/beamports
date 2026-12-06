defmodule EtfPort.MixProject do
  use Mix.Project

  @version "2.0.0"
  @source_url "https://github.com/yoonka/beamports"

  def project do
    [
      app: :etf_port,
      version: @version,
      elixir: "~> 1.16",
      start_permanent: Mix.env() == :prod,
      deps: deps(),
      description: description(),
      package: package(),
      docs: docs(),
      name: "EtfPort",
      source_url: @source_url
    ]
  end

  def application do
    [
      extra_applications: [:logger]
    ]
  end

  defp deps do
    [
      {:ex_doc, "~> 0.31", only: :dev, runtime: false}
    ]
  end

  defp description do
    """
    Runs a program that speaks the beamports protocol (duckport, oxiport,
    tantiport): Erlang terms over {packet, 4}, calls with ids that may
    overlap, declared failures apart from errors, readiness, cancellation
    and restarts.
    """
  end

  defp package do
    [
      name: "etf_port",
      files: ~w(lib .formatter.exs mix.exs README.md LICENSE),
      licenses: ["BSD-3-Clause"],
      links: %{
        "GitHub" => @source_url
      }
    ]
  end

  defp docs do
    [
      main: "readme",
      extras: [
        "README.md": [title: "Overview"]
      ],
      source_url: @source_url,
      source_url_pattern: "#{@source_url}/blob/v#{@version}/etf_port/%{path}#L%{line}"
    ]
  end
end
